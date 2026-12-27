#!/bin/bash
# Throwaway: drives probe.m on a GitHub macOS runner. Never merged, never run on a person's Mac.
set -u
cd "$(dirname "$0")"
export T="$RUNNER_TEMP/probe"
mkdir -p "$T/out"
t() { local s=$1; shift; perl -e 'alarm shift; exec @ARGV or die' "$s" "$@"; local rc=$?; [ $rc = 142 ] && echo "  (killed after ${s}s)"; return $rc; }
h() { printf '\n######## %s\n' "$*"; }
L=dev.agentdeck-probe

h "system"
sw_vers; uname -v; id -un; launchctl managername; csrutil status; launchctl limit

build() { # out build
  clang -fobjc-arc -fmodules -Wno-everything -DBUILD="$2" -framework AppKit -framework Security \
    -framework UserNotifications -framework ServiceManagement -o "$1" probe.m || exit 1
}
build "$T/p1" 1; build "$T/p2" 2

bundle() { # name build -> $T/<name>.app, unsigned as a whole
  local a="$T/$1.app"
  rm -rf "$a"; mkdir -p "$a/Contents/MacOS" "$a/Contents/Resources" "$a/Contents/Library/LaunchAgents"
  sed "s/BUNDLE_ID/$L.$1/" Info.plist > "$a/Contents/Info.plist"
  cp "$T/p$2" "$a/Contents/MacOS/probe"; cp "$T/p$2" "$a/Contents/MacOS/helper"
  sed -e "s/LABEL/$L.agent/" -e "s#OUT#$T/out#" sm-agent.plist > "$a/Contents/Library/LaunchAgents/$L.agent.plist"
}

h "2. a self-signed certificate, never trusted"
K="$T/sign.keychain-db"
cat > "$T/c.cnf" <<C
[req]
distinguished_name=dn
x509_extensions=ext
prompt=no
[dn]
CN=Probe Self Signed
[ext]
basicConstraints=critical,CA:false
keyUsage=critical,digitalSignature
extendedKeyUsage=critical,codeSigning
C
/usr/bin/openssl version
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$T/c.cnf" -keyout "$T/k.pem" -out "$T/c.pem" 2>/dev/null
/usr/bin/openssl pkcs12 -export -inkey "$T/k.pem" -in "$T/c.pem" -name "Probe Self Signed" -passout pass:pw -out "$T/c.p12"
security create-keychain -p pw "$K"; security unlock-keychain -p pw "$K"; security set-keychain-settings "$K"
security import "$T/c.p12" -k "$K" -P pw -T /usr/bin/codesign
security set-key-partition-list -S apple-tool:,apple: -s -k pw "$K" >/dev/null 2>&1; echo "partition rc=$?"
security list-keychains -d user -s "$K" $(security list-keychains -d user | tr -d '"')
echo "-- find-identity -p codesigning:"; security find-identity -p codesigning "$K"
sign() { # name kind
  local a="$T/$1.app"
  case $2 in
    linker) ;;
    adhoc) codesign -f -s - -i "$L.$1.helper" "$a/Contents/MacOS/helper" && codesign -f -s - "$a" ;;
    selfsigned) t 30 codesign -f -s "Probe Self Signed" --keychain "$K" -i "$L.$1.helper" "$a/Contents/MacOS/helper" && t 30 codesign -f -s "Probe Self Signed" --keychain "$K" "$a" ;;
  esac 2>&1 | grep -v 'replacing existing'
}

h "3b. file-based keychain in a Library/Keychains folder (these get a partition list), no user interaction allowed"
D="$T/h/Library/Keychains"; mkdir -p "$D"
parts() { security dump-keychain -a "$1" 2>/dev/null | grep -A4 'partition_id' | grep 'description' | sort -u; }
for k in linker adhoc selfsigned; do
  KC="$D/$k.keychain-db"; security create-keychain -p pw "$KC"; security unlock-keychain -p pw "$KC"; security set-keychain-settings "$KC"
  run() { t 20 "$T/$k.app/Contents/MacOS/probe" kc "$1" "$KC" | grep -v 'open=0\|  keychain'; }
  echo "== $k: build 1"; bundle $k 1; sign $k $k; codesign -dvvv "$T/$k.app" 2>&1 | grep '^CDHash='; run add; run get; parts "$KC"
  echo "== $k: build 2, same path"; bundle $k 2; sign $k $k; codesign -dvvv "$T/$k.app" 2>&1 | grep '^CDHash='; run list; run get; run update; run get
  H=$(codesign -dvvv "$T/$k.app" 2>&1 | sed -n 's/^CDHash=//p')
  echo "== $k: build 2 after set-generic-password-partition-list -S cdhash:<build 2>"
  security set-generic-password-partition-list -s agentdeck-probe -a github.com/probe -S "cdhash:$H" -k pw "$KC" >/dev/null 2>&1; echo "rc=$?"; parts "$KC"; run get
  echo "== $k: build 2 deletes and adds again"; run delete; run add; run get
done
echo "== items made by /usr/bin/security: default, and with -A (any app)"
KC="$D/tool.keychain-db"; security create-keychain -p pw "$KC"; security unlock-keychain -p pw "$KC"; security set-keychain-settings "$KC"
for o in "" -A; do
  security add-generic-password $o -s agentdeck-probe -a github.com/probe -w three-3 "$KC"; echo "-- option '$o'"; parts "$KC"
  t 20 security find-generic-password -s agentdeck-probe -a github.com/probe -w "$KC"
  t 20 "$T/adhoc.app/Contents/MacOS/probe" kc get "$KC" | grep get=
  security delete-generic-password -s agentdeck-probe -a github.com/probe "$KC" >/dev/null 2>&1
done

h "6b. notifications for bundles opened by Launch Services (provisional = 64, alert = 4: no prompt)"
gun() { # bundle case opts
  open -n "$T/$1.app" --args gui-un "$T/out" "$2" "$3"; echo "open rc=$?"
  for i in $(seq 1 25); do grep -q -- '-- done' "$T/out/$2.txt" 2>/dev/null && break; sleep 2; done; cat "$T/out/$2.txt" 2>/dev/null || echo "  no output"
}
for k in linker adhoc selfsigned; do
  n=n$k; bundle $n 1; sign $n $k; gun $n $n-build1-ask 68
  gun $n $n-build1-again 0
  bundle $n 2; sign $n $k; gun $n $n-build2-settings 0; gun $n $n-build2-ask 68
  echo "-- $n build 2 run directly"; t 40 "$T/$n.app/Contents/MacOS/probe" un 0 2>&1 | head -4
done

h "10. manual pages"
page() { man "$1" 2>/dev/null | col -bx; }
page launchd.plist > "$T/lp.txt"; wc -l < "$T/lp.txt"
for k in ProcessType AbandonProcessGroup SoftResourceLimits AssociatedBundleIdentifiers EnvironmentVariables LimitLoadToSessionType KeepAlive ExitTimeOut LegacyTimers; do echo "--- $k"; grep -n -A22 "^ *$k <" "$T/lp.txt" | head -34; done
echo "--- open"; page open | grep -n -i -B1 -A6 'environment\|--env' | head -40
echo "--- codesign"; page codesign | grep -n -i -A8 'ad-hoc\|--deep\|-i, --identifier\|--identifier' | head -90
echo "--- security"; page security | grep -n -A22 'set-generic-password-partition-list' | head -40
exit 0

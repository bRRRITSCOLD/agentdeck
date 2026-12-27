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

h "1. signatures: what the linker leaves, cargo's output, nested programs"
codesign -dvv -r- "$T/p1" 2>&1
(cd "$T" && cargo new --quiet hello 2>&1; cd hello && cargo build --quiet 2>&1; codesign -dvv -r- target/debug/hello 2>&1 | grep -E 'Identifier|flags|designated|cdhash')
bundle linker 1
echo "-- bundle with only linker signatures:"; codesign --verify --deep --strict -vv "$T/linker.app" 2>&1; codesign -dvv "$T/linker.app" 2>&1 | grep -E 'Identifier|flags|Info|Sealed'
bundle outer 1
echo "-- codesign -s - on the bundle only (no --deep):"; codesign -s - "$T/outer.app" 2>&1; echo "rc=$?"
codesign --verify --deep --strict -vv "$T/outer.app" 2>&1
for f in probe helper; do echo "-- $f"; codesign -dvv -r- "$T/outer.app/Contents/MacOS/$f" 2>&1 | grep -E 'Identifier|flags|designated|Info|Sealed'; done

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
for k in adhoc selfsigned; do for b in 1 2; do bundle $k $b; sign $k $k; echo "-- $k build $b"; codesign -dvv -r- "$T/$k.app" 2>&1 | grep -E '^Identifier|flags|designated|Authority|TeamId'; done; done
echo "-- does build 2 satisfy build 1's designated requirement?"
for k in adhoc selfsigned; do
  bundle $k 1; sign $k $k; codesign -d -r "$T/$k.req" "$T/$k.app" 2>/dev/null; sed -i '' 's/designated => //; s/^# //' "$T/$k.req"
  bundle $k 2; sign $k $k; echo "$k:"; codesign --verify -vv -R "$T/$k.req" "$T/$k.app" 2>&1 | tail -1
done

h "3. file-based keychain across a rebuild (no user interaction allowed)"
for k in linker adhoc selfsigned; do
  KC="$T/$k-items.keychain-db"; security create-keychain -p pw "$KC"; security unlock-keychain -p pw "$KC"; security set-keychain-settings "$KC"
  run() { t 20 "$T/$k.app/Contents/MacOS/probe" kc "$1" "$KC"; }
  echo "== $k: build 1"; bundle $k 1; sign $k $k; run add; run get
  security dump-keychain -a "$KC" 2>/dev/null | grep -A3 -i 'partition_id' | grep -i 'description' 
  echo "== $k: build 2, same path"; bundle $k 2; sign $k $k; run list; run get; run update; run get
  if [ $k = selfsigned ]; then
    H=$(codesign -dvvv "$T/$k.app" 2>&1 | sed -n 's/^CDHash=//p')
    echo "== $k: build 2 after 'security set-generic-password-partition-list -S cdhash:$H'"
    security set-generic-password-partition-list -s agentdeck-probe -a github.com/probe -S "cdhash:$H" -k pw "$KC" >/dev/null 2>&1; echo "rc=$?"; run get
  fi
  echo "== $k: build 2 deletes and adds again"; run delete; run add; run get
done
echo "== an item made and read by /usr/bin/security"
KC="$T/tool.keychain-db"; security create-keychain -p pw "$KC"; security unlock-keychain -p pw "$KC"
security add-generic-password -s agentdeck-probe -a github.com/probe -w three-3 "$KC"
t 20 security find-generic-password -s agentdeck-probe -a github.com/probe -w "$KC"
security dump-keychain -a "$KC" 2>/dev/null | grep -A3 -i 'partition_id' | grep -i 'description'
echo "== and read by the probe"; t 20 "$T/adhoc.app/Contents/MacOS/probe" kc get "$KC"

h "4. a keychain of its own through HOME"
security default-keychain -d user
H2="$T/home"; mkdir -p "$H2/Library/Preferences" "$H2/Library/Keychains"
HOME="$H2" security create-keychain -p pw "$H2/Library/Keychains/test.keychain-db"
HOME="$H2" security default-keychain -d user -s "$H2/Library/Keychains/test.keychain-db"
HOME="$H2" security unlock-keychain -p pw "$H2/Library/Keychains/test.keychain-db"
echo "-- with HOME set:"; HOME="$H2" security default-keychain -d user
for op in add get delete get; do HOME="$H2" t 20 "$T/p1" kc $op user-domain; done
echo "-- without:"; security default-keychain -d user

h "5. data protection keychain without entitlements, and with an ad-hoc one"
t 20 "$T/p1" dp; t 20 "$T/adhoc.app/Contents/MacOS/probe" dp; t 20 "$T/selfsigned.app/Contents/MacOS/probe" dp
cat > "$T/ent.plist" <<E
<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>keychain-access-groups</key><array><string>$L.group</string></array></dict></plist>
E
cp "$T/p1" "$T/pent"; codesign -f -s - --entitlements "$T/ent.plist" "$T/pent" 2>&1; t 20 "$T/pent" dp; echo "with keychain-access-groups, ad-hoc: rc=$?"

h "6. notifications: bundle, signature, launch and rebuild (provisional = 64, alert = 4)"
echo "-- a program outside any bundle:"; t 40 "$T/p1" un 0 2>&1 | head -5
un() { t 40 "$T/$1.app/Contents/MacOS/probe" un "$2" 2>&1 | head -12; }
for k in linker adhoc selfsigned; do
  bundle $k 1; sign $k $k
  echo "-- $k build 1, run directly:"; un $k 68
  bundle $k 2; sign $k $k
  echo "-- $k build 2, settings only:"; un $k 0
done

h "7. started by Launch Services from a shell, and by launchd"
export PROBE_FROM_SHELL=1
launch() { # case bundle how opts
  if [ "$3" = shell ]; then open -n "$T/$2.app" --args gui "$T/out" "$1" "$4"
  else
    sed -e "s/LABEL/$L.$1/" -e "s#PROGRAM#/usr/bin/open#" job.plist > "$T/$1.plist"
    /usr/libexec/PlistBuddy -c "Add :ProgramArguments: string -n" -c "Add :ProgramArguments: string $T/$2.app" -c "Add :ProgramArguments: string --args" \
      -c "Add :ProgramArguments: string gui" -c "Add :ProgramArguments: string $T/out" -c "Add :ProgramArguments: string $1" -c "Add :ProgramArguments: string $4" "$T/$1.plist"
    launchctl bootstrap "gui/$(id -u)" "$T/$1.plist"; echo "bootstrap rc=$?"
  fi
}
bundle gui1 1; sign gui1 adhoc; bundle gui2 1; sign gui2 adhoc
launch open-shell gui1 shell 4
launch open-launchd gui2 launchd 0
echo "-- a daemon started straight from this shell"
("$T/adhoc.app/Contents/MacOS/probe" daemon "$T/out" from-shell >/dev/null 2>&1 &)
echo "-- a launchd user agent from a plist"
sed -e "s/LABEL/$L.plain-agent/" -e "s#PROGRAM#$T/adhoc.app/Contents/MacOS/probe#" job.plist > "$T/agent.plist"
/usr/libexec/PlistBuddy -c "Add :ProgramArguments: string agent" -c "Add :ProgramArguments: string $T/out" -c "Add :ProgramArguments: string plain-agent" "$T/agent.plist"
launchctl bootstrap "gui/$(id -u)" "$T/agent.plist"; echo "bootstrap rc=$?"

h "8. SMAppService from ad-hoc and self-signed bundles"
for k in adhoc selfsigned; do
  bundle $k 1; sign $k $k; t 30 "$T/$k.app/Contents/MacOS/probe" sm "$T/out" sm-$k; cat "$T/out/sm-$k.txt"; sleep 4
  launchctl print "gui/$(id -u)/$L.agent" 2>&1 | grep -E 'state =|program|last exit|path =|spawn type|runs' | head -8
  echo "-- $k rebuilt under it"; bundle $k 2; sign $k $k; launchctl kickstart -k "gui/$(id -u)/$L.agent" 2>&1; sleep 4
  launchctl print "gui/$(id -u)/$L.agent" 2>&1 | grep -E 'state =|last exit|runs' | head -5
  t 30 "$T/$k.app/Contents/MacOS/probe" sm "$T/out" sm-$k-un unregister; cat "$T/out/sm-$k-un.txt"
done

h "waiting for the daemons"
for i in $(seq 1 45); do
  n=$(grep -l -- '-- done' "$T/out"/*.txt 2>/dev/null | wc -l); [ "$n" -ge 7 ] && break; sleep 4
done
for f in "$T/out"/*.txt; do h "log $(basename "$f")"; cat "$f"; done

h "9. what tccd attributed the reads to"
log show --last 8m --info --debug --style compact --predicate 'subsystem == "com.apple.TCC"' 2>/dev/null > "$T/tcc.log"
wc -l < "$T/tcc.log"
grep -E 'SystemPolicyDocuments|AUTHREQ_ATTRIBUTION' "$T/tcc.log" | grep -i 'probe' | cut -c1-900 | sort -u -k6 | head -40
exit 0

#!/bin/bash
# Throwaway: drives probe.m on a GitHub macOS runner. Never merged, never run on a person's Mac.
set -u
cd "$(dirname "$0")"
T="$RUNNER_TEMP/probe"; mkdir -p "$T/apps" "$T/aside"
h() { printf '\n######## %s\n' "$*"; }
L=dev.agentdeck-probe
h "system"; sw_vers; csrutil status; id -Gn; ls -lde /Applications; ls -ld ~/Applications ~/.local/bin 2>&1
h "tools without Xcode"; for x in codesign iconutil sips ditto plutil; do command -v $x; done
echo "command line tools:"; ls /Library/Developer/CommandLineTools/usr/bin | grep -E '^(metal|metallib|actool|clang|codesign_allocate|ld)$'
for b in 1 2; do clang -fobjc-arc -fmodules -Wno-everything -DBUILD=$b -framework Foundation -framework Security -o "$T/p$b" probe.m || exit 1; done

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
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$T/c.cnf" -keyout "$T/k.pem" -out "$T/c.pem" 2>/dev/null
/usr/bin/openssl pkcs12 -export -inkey "$T/k.pem" -in "$T/c.pem" -name "Probe Self Signed" -passout pass:pw -out "$T/c.p12"
security create-keychain -p pw "$K"; security unlock-keychain -p pw "$K"; security set-keychain-settings "$K"
security import "$T/c.p12" -k "$K" -P pw -T /usr/bin/codesign >/dev/null
security set-key-partition-list -S apple-tool:,apple: -s -k pw "$K" >/dev/null 2>&1
security list-keychains -d user -s "$K" $(security list-keychains -d user | tr -d '"')

bundle() { # path build kind
  rm -rf "$1"; mkdir -p "$1/Contents/MacOS"
  sed "s/BUNDLE_ID/$L.$3/" Info.plist > "$1/Contents/Info.plist"
  cp "$T/p$2" "$1/Contents/MacOS/probe"; cp "$T/p$2" "$1/Contents/MacOS/helper"
  local id=-; [ "$3" = selfsigned ] && id="Probe Self Signed"
  codesign -f -s "$id" -i "$L.$3.helper" "$1/Contents/MacOS/helper" 2>/dev/null && codesign -f -s "$id" "$1" 2>/dev/null
  codesign --verify --strict "$1" || echo "  bundle doesn't verify"
}
D="$T/h/Library/Keychains"; mkdir -p "$D"
new_kc() { KC="$D/$1.keychain-db"; security create-keychain -p pw "$KC"; security unlock-keychain -p pw "$KC"; security set-keychain-settings "$KC"; }
start() { # app -> daemon on fd 3
  rm -f "$T/in"; mkfifo "$T/in"; "$1/Contents/MacOS/helper" daemon "$KC" < "$T/in" & PID=$!; exec 3> "$T/in"
}
ask() { echo "$1" >&3; sleep 1; echo "  codesign --verify <pid>: $(codesign --verify -vv $PID 2>&1 | tr '\n' ' ')"; }
stop() { exec 3>&-; wait $PID 2>/dev/null; }

for k in adhoc selfsigned; do
  A="$T/apps/$k.app"
  h "$k: old bundle moved aside and kept, new one in its place, then the old one deleted"
  new_kc $k-aside; bundle "$A" 1 $k; "$A/Contents/MacOS/helper" add "$KC"; start "$A"; ask untouched
  bundle "$T/apps/new-$k.app" 2 $k; mv "$A" "$T/aside/$k.app"; mv "$T/apps/new-$k.app" "$A"; ask moved-aside
  echo "-- the new build, started now:"; "$A/Contents/MacOS/helper" once "$KC"
  rm -rf "$T/aside/$k.app"; ask aside-deleted; stop
  h "$k: old bundle deleted, new one copied to its place"
  new_kc $k-rm; bundle "$A" 1 $k; "$A/Contents/MacOS/helper" add "$KC"; start "$A"
  bundle "$T/apps/new-$k.app" 2 $k; rm -rf "$A"; ditto "$T/apps/new-$k.app" "$A"; ask replaced; stop
  h "$k: ditto over the running bundle"
  new_kc $k-over; bundle "$A" 1 $k; "$A/Contents/MacOS/helper" add "$KC"; start "$A"
  ditto "$T/apps/new-$k.app" "$A"; ask overwritten; stop
done

h "through a symlink"
new_kc link; ln -s "$T/apps/adhoc.app/Contents/MacOS/helper" "$T/link"; "$T/link" once "$KC" | head -3
exit 0

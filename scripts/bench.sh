#!/bin/bash
# End-to-end test: a KDE session limited to a few CPUs, and a probe client on other CPUs.
# Checks typing, then drags a window by its title bar and reports frame pacing.
# Usage: bench.sh [host cpus, e.g. 0-3] [drag seconds] [extra slip-host options]
cd "$(dirname "$0")/.."; CPUS=${1:-0-3}; SECS=${2:-10}; shift 2 2>/dev/null || shift $#
N=slip-bench-$$; OUT=${OUT:-$(mktemp -d)}
docker run -d --name $N --cpuset-cpus "$CPUS" --device /dev/dri -v "$PWD:/src:ro" -v slip-target:/target:ro \
  -e SLIP_SOFTWARE_GL=1 -e SLIP_HOST_BIN=/target/release/slip-host -e LANG=C.UTF-8 \
  -e SLIP_APP='foot -o colors-dark.background=1e1e24 bash --norc -c "for i in \$(seq 40); do echo \"\$i \$RANDOM the quick brown fox jumps over the lazy dog { return foo(bar, baz); }\"; done; exec bash --norc"' \
  slip-dev bash -c 'exec /src/scripts/session.sh --stats "$@"' _ "$@" >/dev/null || exit 1
trap 'docker logs $N > "$OUT/host.log" 2>&1; docker exec $N bash -c "tail -n 40 /tmp/slip-session.*/logs/*" > "$OUT/session.log" 2>&1; docker rm -f $N >/dev/null; echo "logs: $OUT"' EXIT
for _ in $(seq 60); do docker logs $N 2>&1 | grep -q '^ready on' && break; [ "$(docker inspect -f "{{.State.Running}}" $N)" = true ] || { echo "host exited"; exit 1; }; sleep 0.5; done
docker logs $N 2>&1 | grep '^ready on' || { docker logs $N 2>&1 | tail -20; exit 1; }
KEY=$(docker exec $N /target/release/slip-host --show-key)
in_session() { docker exec $N bash -c 'export DBUS_SESSION_BUS_ADDRESS=$(tr "\0" "\n" < /proc/$(pgrep -o wireplumber)/environ | sed -n "s/^DBUS_SESSION_BUS_ADDRESS=//p"); '"$1"; }
in_session 'echo "for(const w of workspace.windowList()) if(w.normalWindow){w.setMaximize(false,false);w.frameGeometry={x:50,y:50,width:1150,height:750};}" > /tmp/s.js
  gdbus call --session --dest org.kde.KWin --object-path /Scripting --method org.kde.kwin.Scripting.loadScript /tmp/s.js s; gdbus call --session --dest org.kde.KWin --object-path /Scripting --method org.kde.kwin.Scripting.start' >/dev/null
sleep 1
probe() { docker run --rm --cpuset-cpus 12-15 --network container:$N -v slip-target:/target:ro -v "$OUT:/out" -e SLIP_KEY="$KEY" slip-dev /target/release/slip-probe 127.0.0.1:47800 "$@"; }
echo "-- typing"; probe --seconds 4 --type-file /tmp/typed
echo "typed file holds: $(docker exec $N cat /tmp/typed 2>&1)"
echo "-- window drag"
ticks() { docker exec $N bash -c 'for p in kwin_wayland slip-host; do awk "{print \$14+\$15}" /proc/$(pgrep -o -x $p)/stat; done' | tr '\n' ' '; }
a=($(ticks)); probe --seconds "$SECS" --drag 0.3,0.057 --dump /out/drag.h264 & sleep 1.5; a=($(ticks)); t=$(date +%s%N); sleep $((SECS - 3)); b=($(ticks)); t=$((($(date +%s%N) - t) / 10000000)); wait $!
echo "cpu, % of one core: kwin $(((b[0]-a[0])*100/t)), slip-host $(((b[1]-a[1])*100/t))"
docker logs $N 2>&1 | grep drawn | tail -4

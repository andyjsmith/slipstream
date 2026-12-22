#!/bin/bash
# Try it out on one PC: runs a full Plasma desktop in a container and shares it.
# Usage: demo.sh [start|view|stop|logs]
#   view opens the Windows viewer from WSL; extra options go to it, e.g. "view --fullscreen"
#   options after start go to the host, e.g. "start --bitrate-mbps 100"; see "slip-host --help"
#   SLIP_CPUS=0-3 demo.sh start   limits the desktop to those CPUs, like a small VM (default 0-7)
cd "$(dirname "$0")/.."; N=${SLIP_NAME:-slip-demo}; PORT=${SLIP_PORT:-47800}
address() { ip -4 -o addr show eth0 | sed -E 's/.*inet ([0-9.]+).*/\1/'; }
key() { docker exec $N /target/release/slip-host --show-key; }
case ${1:-start} in
  view)
    shift
    EXE=$(ls /mnt/c/Users/*/slip-build/release/slip-viewer.exe 2>/dev/null | head -1)
    [ -n "$EXE" ] || { scripts/viewer-build.sh || exit; EXE=$(ls /mnt/c/Users/*/slip-build/release/slip-viewer.exe | head -1); }
    SLIP_KEY=$(key) || { echo "start the desktop first: scripts/demo.sh start"; exit 1; }
    export SLIP_KEY WSLENV="SLIP_KEY:${WSLENV:-}"
    cd /mnt/c && exec "$EXE" "$(address):$PORT" "$@" ;;
  stop) docker rm -f $N; exit ;;
  logs) exec docker logs -f $N ;;
  start) [ $# -eq 0 ] || shift ;;
  *) sed -n '2,6p' "$0"; exit 2 ;;
esac
docker image inspect slip-dev >/dev/null 2>&1 || docker build -t slip-dev -f docker/dev.Dockerfile docker || exit
docker image inspect slip-plasma >/dev/null 2>&1 || docker build -t slip-plasma -f docker/plasma.Dockerfile docker || exit
scripts/dev.sh cargo build --release -q -p slip-host || exit
docker rm -f $N >/dev/null 2>&1
# KWin draws on the CPU here, and gets its memory through the card's main node; see session.sh.
docker run -d --name $N --init --network host --shm-size 1g --user u --cpuset-cpus "${SLIP_CPUS:-0-7}" \
  --device /dev/dri/card0:/dev/dri/renderD128 --group-add "$(stat -c %g /dev/dri/card0)" \
  -v "$PWD/scripts:/scripts:ro" -v slip-target:/target:ro -v "${SLIP_HOME_VOLUME:-slip-home}":/home/u -w /home/u \
  -e HOME=/home/u -e SHELL=/bin/bash -e LANG=C.UTF-8 -e SLIP_SOFTWARE_GL=1 -e SLIP_HOST_BIN=/target/release/slip-host \
  slip-plasma /scripts/session.sh --stats --port "$PORT" "$@" >/dev/null || exit
for _ in $(seq 60); do
  docker logs $N 2>&1 | grep '^ready on' && break
  [ "$(docker inspect -f '{{.State.Running}}' $N)" = true ] || { docker logs $N 2>&1 | tail -20; exit 1; }
  sleep 0.5
done
echo "Open it with: scripts/demo.sh view"
echo "Or in a Windows terminal: & \"\$env:USERPROFILE\\slip-build\\release\\slip-viewer.exe\" $(address):$PORT --key $(key)"

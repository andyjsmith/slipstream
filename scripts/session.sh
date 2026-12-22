#!/bin/bash
# Starts a desktop of its own, without a monitor, and shares it with slip-host.
# Usage: session.sh [--desktop kde|gnome|xfce|mate] [slip-host options]
#   Without --desktop, the first installed one of these is used, in this order.
#   SLIP_SIZE=1920x1080   size until a viewer asks for another (KDE, XFCE and MATE)
#   SLIP_MAX_SIZE=7680x4320  largest size of all screens together on XFCE and MATE
#   SLIP_APP="foot"       run this program instead of the desktop's panels
#   SLIP_SOFTWARE_GL=1    draw on the CPU even if there is a GPU
#   SLIP_ISOLATED=1       stay apart from the user's own services even if nobody is logged in
#
# If the user has no desktop open, this becomes the user's normal session. That needs the user's systemd
# services, which run after "loginctl enable-linger". If a desktop is open already, this one gets a
# separate message bus and sound server, and sandboxed apps (snaps, Flatpaks) may not start in it.
set -eu
DESKTOP=${SLIP_DESKTOP:-}; ARGS=()
while [ $# -gt 0 ]; do
  case $1 in
    --desktop) DESKTOP=${2:?--desktop needs a name}; shift 2 ;;
    --desktop=*) DESKTOP=${1#*=}; shift ;;
    *) ARGS+=("$1"); shift ;;
  esac
done
set -- ${ARGS[@]+"${ARGS[@]}"}
have() { command -v "$1" >/dev/null; }
if [ -z "$DESKTOP" ]; then
  if have kwin_wayland; then DESKTOP=kde; elif have gnome-shell; then DESKTOP=gnome
  elif have xfce4-session; then DESKTOP=xfce; elif have mate-session; then DESKTOP=mate
  else echo "no supported desktop is installed" >&2; exit 1; fi
fi
# Whether the graphics card at this place in /sys can draw by itself. Most virtual ones cannot.
has_3d() {
  local f
  case $(basename "$(readlink -f "$1/driver")") in
    bochs*|cirrus*|qxl|vgem|vkms|vboxvideo|simple*|ast|mgag200|hyperv*) return 1 ;;
    virtio*) for f in "$1"/features "$1"/virtio*/features; do [ ! -r "$f" ] || [[ $(<"$f") != 0* ]] || return 1; done ;;
  esac
}
HOST=${SLIP_HOST_BIN:-slip-host}
have "$HOST" || { echo "slip-host not found: put it on the PATH or set SLIP_HOST_BIN" >&2; exit 1; }

if [ -z "${SLIP_IN_SESSION:-}" ]; then
  # Everything the session bus starts inherits these, so they are set before it.
  export SLIP_IN_SESSION=1 SLIP_DESKTOP=$DESKTOP
  unset DISPLAY WAYLAND_DISPLAY SESSION_MANAGER DBUS_SESSION_BUS_ADDRESS
  case $DESKTOP in
    kde) export XDG_CURRENT_DESKTOP=KDE XDG_SESSION_TYPE=wayland XDG_SESSION_DESKTOP=KDE XDG_MENU_PREFIX=plasma-
      # KWin crashes if these are set while the Plasma packages are missing.
      if have plasmashell; then export KDE_FULL_SESSION=true KDE_SESSION_VERSION=6; fi ;;
    gnome) export XDG_CURRENT_DESKTOP=GNOME XDG_SESSION_TYPE=wayland XDG_SESSION_DESKTOP=gnome XDG_MENU_PREFIX=gnome-
      if [ -d /usr/share/gnome-shell/modes ] && [ -e /usr/share/gnome-shell/modes/ubuntu.json ]; then
        export XDG_CURRENT_DESKTOP=ubuntu:GNOME GNOME_SHELL_SESSION_MODE=ubuntu
      fi ;;
    xfce) export XDG_CURRENT_DESKTOP=XFCE XDG_SESSION_TYPE=x11 XDG_SESSION_DESKTOP=xfce XDG_MENU_PREFIX=xfce- ;;
    mate) export XDG_CURRENT_DESKTOP=MATE XDG_SESSION_TYPE=x11 XDG_SESSION_DESKTOP=mate XDG_MENU_PREFIX=mate- ;;
    *) echo "unknown desktop '$DESKTOP': use kde, gnome, xfce or mate" >&2; exit 2 ;;
  esac
  if [ -n "${SLIP_SOFTWARE_GL:-}" ]; then export LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe; fi
  swap=()
  for node in /dev/dri/renderD*; do
    [ "$DESKTOP" = kde ] && [ -e "$node" ] || break
    # A container can be given the main node under this name already. Those have numbers below 128.
    [ $((0x$(stat -c %T "$node"))) -ge 128 ] || break
    sys=/sys/class/drm/${node##*/}/device; need=$node
    if [ -n "${SLIP_SOFTWARE_GL:-}" ] || ! has_3d "$sys"; then
      # Drawing happens on the CPU, but KWin still gets its memory from this device, and the kernel only
      # allows that through the card's main node. Without it, programs stop drawing after a moment.
      # The whole session gets the same view of the device, or KWin could not tell which program asks
      # to see the screen, and would refuse them all.
      need=/dev/dri/$(ls "$sys/drm" | grep -m1 card)
      have bwrap || { echo "KDE needs bubblewrap (bwrap) on this graphics card" >&2; exit 1; }
      swap=(bwrap --dev-bind / / --dev-bind "$need" "$node" --)
    fi
    if ! { [ -r "$need" ] && [ -w "$need" ]; }; then
      echo "KDE cannot share its screen, because $(id -un) may not use the graphics device $need." >&2
      echo "Allow it with: sudo usermod -aG $(stat -c %G "$need") $(id -un)   then log out and in again." >&2
      exit 1
    fi
    break # KWin uses the first one too.
  done
  user_dir=/run/user/$(id -u)
  shopt -s nullglob; open=("$user_dir"/wayland-*); shopt -u nullglob
  export SLIP_USER_SESSION=
  if [ -z "${SLIP_ISOLATED:-}" ] && [ ${#swap[@]} = 0 ] && [ -S "$user_dir/bus" ] && [ ${#open[@]} = 0 ] &&
    XDG_RUNTIME_DIR=$user_dir systemctl --user show-environment >/dev/null 2>&1 &&
    ! XDG_RUNTIME_DIR=$user_dir systemctl --user is-active -q graphical-session.target; then
    export SLIP_USER_SESSION=1 XDG_RUNTIME_DIR=$user_dir DBUS_SESSION_BUS_ADDRESS=unix:path=$user_dir/bus
    SLIP_DIR=$(mktemp -d "$user_dir/slip-session.XXXXXX"); run=("$0")
  else
    echo "note: running apart from the user's own session, so sandboxed apps such as snaps may not start" >&2
    SLIP_DIR=$(mktemp -d /tmp/slip-session.XXXXXX); export XDG_RUNTIME_DIR=$SLIP_DIR; run=(${swap[@]+"${swap[@]}"} dbus-run-session -- "$0")
  fi
  export SLIP_DIR
  finish() { trap '' TERM INT; kill "$(cat "$SLIP_DIR/pid" 2>/dev/null)" 2>/dev/null || true; wait "$child" || true; status=143; }
  trap finish TERM INT
  status=0; "${run[@]}" "$@" & child=$!
  wait $child || status=$?
  trap '' TERM INT
  # Programs that did not notice the end of the desktop. Only this session's have this folder's name in them.
  for p in /proc/[0-9]*; do
    if [ "${p#/proc/}" != $$ ] && [ -O "$p" ] && tr '\0' '\n' 2>/dev/null <"$p/environ" | grep -qxF "SLIP_DIR=$SLIP_DIR"; then
      kill "${p#/proc/}" 2>/dev/null || true
    fi
  done
  # The document portal mounts the user's shared files here; never delete through a mount.
  for d in doc gvfs; do fusermount3 -uz "$SLIP_DIR/$d" 2>/dev/null || true; done
  rm -rf --one-file-system -- "$SLIP_DIR"
  exit $status
fi
echo $$ >"$SLIP_DIR/pid"

export SLIP_SIZE=${SLIP_SIZE:-1920x1080}; SIZE=$SLIP_SIZE
MEDIA=()
# The desktop goes first: GNOME crashes when PipeWire disappears under it.
stop_all() {
  trap - EXIT
  local p rest=()
  if [ -n "$SLIP_USER_SESSION" ]; then
    systemctl --user stop slip-session.target graphical-session.target 2>/dev/null || true
    rm -f "$UNITS/slip-session.target" "$XDG_RUNTIME_DIR/xauth_slip"
    # Leave nothing behind that would point later sessions at this desktop.
    systemctl --user unset-environment WAYLAND_DISPLAY DISPLAY XAUTHORITY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE \
      XDG_SESSION_DESKTOP XDG_MENU_PREFIX KDE_FULL_SESSION KDE_SESSION_VERSION 2>/dev/null || true
  fi
  for p in $(jobs -p); do [[ " ${MEDIA[*]} " == *" $p "* ]] || rest+=("$p"); done
  kill ${rest[@]+"${rest[@]}"} 2>/dev/null || true
  for _ in $(seq 30); do kill -0 ${rest[@]+"${rest[@]}"} 2>/dev/null || break; sleep 0.1; done
  kill -9 ${rest[@]+"${rest[@]}"} 2>/dev/null || true
  kill ${MEDIA[@]+"${MEDIA[@]}"} 2>/dev/null || true
  wait 2>/dev/null || true
}
trap stop_all EXIT
trap 'exit 143' TERM INT
LOGS=$SLIP_DIR/logs; mkdir -p "$LOGS"
start() { local log=$1; shift; "$@" >"$LOGS/$log" 2>&1 & }

UNITS=$XDG_RUNTIME_DIR/systemd/user
if [ -n "$SLIP_USER_SESSION" ]; then
  systemctl --user start pipewire.service wireplumber.service
  systemctl --user start pipewire-pulse.service 2>/dev/null || true
else
  start pipewire pipewire
  sleep 0.3
  start wireplumber wireplumber
  if have pipewire-pulse; then start pulse pipewire-pulse; fi
fi
MEDIA=($(jobs -p))

# Sandboxes only let programs through to sockets with names like this one.
SOCKET=wayland-7
wait_wayland() {
  for _ in $(seq 80); do [ -S "$XDG_RUNTIME_DIR/$SOCKET" ] && break; sleep 0.25; done
  [ -S "$XDG_RUNTIME_DIR/$SOCKET" ] || { echo "$1 did not start:" >&2; tail -20 "$LOGS/$1" >&2; exit 1; }
  export WAYLAND_DISPLAY=$SOCKET
  sleep 1
}
# Programs started through the session bus must find the display too.
share_env() {
  dbus-update-activation-environment ${SLIP_USER_SESSION:+--systemd} XDG_RUNTIME_DIR XDG_CURRENT_DESKTOP XDG_SESSION_TYPE XDG_SESSION_DESKTOP \
    XDG_MENU_PREFIX ${WAYLAND_DISPLAY:+WAYLAND_DISPLAY} ${DISPLAY:+DISPLAY} ${XAUTHORITY:+XAUTHORITY} \
    ${KDE_FULL_SESSION:+KDE_FULL_SESSION KDE_SESSION_VERSION} 2>/dev/null
  if [ -n "$SLIP_USER_SESSION" ]; then
    # Many desktop services only run while a graphical session does.
    mkdir -p "$UNITS"
    printf '[Unit]\nDescription=Slipstream session\nBindsTo=graphical-session.target\nBefore=graphical-session.target\n' \
      >"$UNITS/slip-session.target"
    systemctl --user daemon-reload
    systemctl --user start slip-session.target
  fi
}
stop_service() {
  local pid
  pid=$(gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
    --method org.freedesktop.DBus.GetConnectionUnixProcessID "$1" 2>/dev/null | grep -oE '[0-9]+,' | tr -d ,) || return 0
  kill "$pid" 2>/dev/null || return 0
  for _ in $(seq 20); do kill -0 "$pid" 2>/dev/null || return 0; sleep 0.1; done
}
start_x() {
  export XAUTHORITY=$SLIP_DIR/xauth
  # Sandboxes let programs read this name, which other display managers use too.
  if [ -n "$SLIP_USER_SESSION" ]; then XAUTHORITY=$XDG_RUNTIME_DIR/xauth_slip; rm -f "$XAUTHORITY"; fi
  local n cookie; cookie=$(mcookie)
  # The server accepts only programs that know the cookie, not every user on the machine.
  xauth -q -f "$XAUTHORITY" add :0 . "$cookie" 2>/dev/null
  # Window managers draw once per tick of the server's clock, 60 Hz by default. The host limits what is sent.
  local tick=(); Xvfb -help 2>&1 | grep -q -- -fakescreenfps && tick=(-fakescreenfps 240)
  Xvfb "${tick[@]}" -displayfd 5 -screen 0 "${SLIP_MAX_SIZE:-7680x4320}x24" -auth "$XAUTHORITY" -nolisten tcp -dpi 96 \
    5>"$SLIP_DIR/display" >"$LOGS/xvfb" 2>&1 &
  for _ in $(seq 40); do n=$(cat "$SLIP_DIR/display"); [ -n "$n" ] && break; sleep 0.25; done
  [ -n "$n" ] || { echo "Xvfb did not start:" >&2; tail -5 "$LOGS/xvfb" >&2; exit 1; }
  export DISPLAY=:$n
  xauth -q add "$DISPLAY" . "$cookie" 2>/dev/null
}

if [ -n "$SLIP_USER_SESSION" ]; then
  dbus-update-activation-environment --systemd XDG_CURRENT_DESKTOP XDG_SESSION_TYPE XDG_SESSION_DESKTOP 2>/dev/null
fi
case $DESKTOP in
  kde)
    # Qt programs wake the portal as they start. KWin must not: the portal would run before there is
    # anything to draw on, and without its KDE part.
    if [ -n "$SLIP_USER_SESSION" ]; then
      systemctl --user stop xdg-desktop-portal.service plasma-xdg-desktop-portal-kde.service 2>/dev/null || true
    fi
    QT_NO_XDG_DESKTOP_PORTAL=1 KWIN_COMPOSE=${KWIN_COMPOSE:-O2} start kwin kwin_wayland --virtual \
      --width "${SIZE%x*}" --height "${SIZE#*x}" --no-lockscreen --xwayland --socket $SOCKET
    wait_wayland kwin
    if [ -z "$SLIP_USER_SESSION" ]; then stop_service org.freedesktop.portal.Desktop; fi
    share_env
    # The portal only accepts an app whose Exec program exists.
    data=${XDG_DATA_HOME:-$HOME/.local/share}/applications; mkdir -p "$data"
    printf '[Desktop Entry]\nType=Application\nName=Slipstream Host\nExec=%s\nNoDisplay=true\n' \
      "$(command -v "$HOST")" > "$data/io.github.slipstream.Host.desktop"
    # This desktop exists to be shared, and starting it is the consent, so nobody has to click a dialog in it.
    gdbus call --session --dest org.freedesktop.impl.portal.PermissionStore \
      --object-path /org/freedesktop/impl/portal/PermissionStore \
      --method org.freedesktop.impl.portal.PermissionStore.SetPermission \
      kde-authorized true remote-desktop io.github.slipstream.Host "['yes']" >/dev/null
    if [ -z "${SLIP_APP:-}" ] && have plasmashell; then
      kbuildsycoca6 >"$LOGS/sycoca" 2>&1 || true
      start plasmashell plasmashell
    fi ;;
  gnome)
    # No screen yet: the host adds a virtual one of the size the viewer wants.
    # GNOME wakes the portal while it starts, which only works in an announced session.
    if [ -n "$SLIP_USER_SESSION" ]; then WAYLAND_DISPLAY=$SOCKET share_env; fi
    start gnome-shell gnome-shell --headless --wayland-display $SOCKET
    wait_wayland gnome-shell
    share_env
    for _ in $(seq 40); do
      gdbus call --session --dest org.gnome.Mutter.RemoteDesktop --object-path /org/gnome/Mutter/RemoteDesktop \
        --method org.freedesktop.DBus.Peer.Ping >/dev/null 2>&1 && break
      sleep 0.25
    done
    for d in /usr/libexec/gsd-xsettings /usr/libexec/gsd-media-keys /usr/libexec/gsd-color; do
      if [ -z "${SLIP_APP:-}" ] && [ -x "$d" ]; then start "${d##*/}" "$d"; fi
    done ;;
  xfce|mate)
    for p in Xvfb xauth mcookie; do have $p || { echo "$p is needed for X11 desktops" >&2; exit 1; }; done
    start_x; share_env
    if [ -z "${SLIP_APP:-}" ]; then
      if [ "$DESKTOP" = xfce ]; then start xfce xfce4-session; else start mate mate-session; fi
    elif [ "$DESKTOP" = xfce ]; then start xfwm4 xfwm4; else start marco marco; fi
    sleep 1 ;;
esac
if [ -n "${SLIP_APP:-}" ]; then start app bash -c "$SLIP_APP"; fi
"$HOST" "$@" &
wait $!

#!/bin/bash
# Starts a desktop of its own, without a monitor, and shares it with slip-host.
# Usage: session.sh [--desktop NAME] [slip-host options]
#   NAME is kde, gnome, xfce, mate, lxde, lxqt, cinnamon, cosmic, sway or any other name in /usr/share/xsessions or
#   /usr/share/wayland-sessions. Without --desktop, ~/.config/slip-host/desktop or /etc/slip-host/desktop can hold the name.
#   Otherwise it is the first one of these that is installed.
#   SLIP_SIZE=1920x1080   size until a viewer asks for another (all but GNOME)
#   SLIP_MAX_SIZE=7680x4320  largest size of all screens together on X11
#   SLIP_APP="foot"       run this program instead of the desktop's panels
#   SLIP_SOFTWARE_GL=1    draw on the CPU even if there is a GPU
#   SLIP_ISOLATED=1       stay apart from the user's own services even if nobody is logged in
#
# If the user has no desktop open, this becomes the user's normal session. That needs the user's systemd
# services, which run after "loginctl enable-linger". If a desktop is open already, this one gets a
# separate message bus and sound server, and sandboxed apps (snaps, Flatpaks) may not start in it.
set -eu
DESKTOP=${SLIP_DESKTOP:-}; ARGS=(); only_type=
while [ $# -gt 0 ]; do
  case $1 in
    --desktop) DESKTOP=${2:?--desktop needs a name}; shift 2 ;;
    --desktop=*) DESKTOP=${1#*=}; shift ;;
    --type) only_type=1; shift ;; # says "x11" or "wayland", for the service
    *) ARGS+=("$1"); shift ;;
  esac
done
set -- ${ARGS[@]+"${ARGS[@]}"}
have() { command -v "$1" >/dev/null; }
# A word in one of these files picks the desktop, for one user or for everyone.
for f in "${XDG_CONFIG_HOME:-$HOME/.config}/slip-host/desktop" /etc/slip-host/desktop; do
  if [ -z "$DESKTOP" ] && [ -r "$f" ]; then read -r DESKTOP <"$f" || true; fi
done
if [ -z "$DESKTOP" ]; then
  if have kwin_wayland; then DESKTOP=kde; elif have gnome-shell; then DESKTOP=gnome
  elif have xfce4-session; then DESKTOP=xfce; elif have mate-session; then DESKTOP=mate
  else
    for f in cosmic lxqt LXDE cinnamon /usr/share/xsessions/*.desktop /usr/share/wayland-sessions/*.desktop; do
      f=${f##*/}; f=${f%.desktop}
      if [ -r "/usr/share/xsessions/$f.desktop" ] || [ -r "/usr/share/wayland-sessions/$f.desktop" ]; then DESKTOP=$f; break; fi
    done
    [ -n "$DESKTOP" ] || { echo "no desktop is installed" >&2; exit 1; }
  fi
fi
case $DESKTOP in lxde) DESKTOP=LXDE ;; kde-x11) DESKTOP=plasmax11 ;; esac
# What KDE and GNOME call their Wayland sessions. These two do not run inside an X11 screen like the others.
if [ ! -r "/usr/share/xsessions/$DESKTOP.desktop" ]; then
  case $DESKTOP in plasma|plasmawayland) DESKTOP=kde ;; ubuntu|ubuntu-wayland|gnome-wayland) DESKTOP=gnome ;; esac
fi
# On Wayland, Plasma 5 gives others no input. On X11 it works, and there its session has another name.
if [ "$DESKTOP" = kde ] && have kwin_wayland && ldd "$(command -v kwin_wayland)" 2>/dev/null | grep -q libKF5; then DESKTOP=plasmax11; fi
if [ "$DESKTOP" = plasmax11 ] && [ ! -r /usr/share/xsessions/plasmax11.desktop ] && [ -r /usr/share/xsessions/plasma.desktop ]; then DESKTOP=plasma; fi
# Other desktops describe themselves: how they are started, and what they call themselves.
XSESSION=/usr/share/xsessions/$DESKTOP.desktop NESTED=
# Wayland desktops other than KDE and GNOME run as the only window of a virtual X11 screen.
case $DESKTOP in
  kde|gnome|xfce|mate) ;;
  *) f=/usr/share/wayland-sessions/$DESKTOP.desktop; if [ ! -r "$XSESSION" ] && [ -r "$f" ]; then XSESSION=$f NESTED=1; fi ;;
esac
if [ -n "$only_type" ]; then case $DESKTOP$NESTED in kde|gnome|*1) echo wayland ;; *) echo x11 ;; esac; exit; fi
from_xsession() { sed -n "s/^$1=//p" "$XSESSION" | head -1; }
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
    *) [ -r "$XSESSION" ] && [[ $DESKTOP != */* ]] || { echo "unknown desktop '$DESKTOP': it is not in /usr/share/xsessions or /usr/share/wayland-sessions" >&2; exit 2; }
      names=$(from_xsession DesktopNames | tr ';' ':'); names=${names%:}
      export XDG_CURRENT_DESKTOP=${names:-$DESKTOP} XDG_SESSION_TYPE=x11 XDG_SESSION_DESKTOP=$DESKTOP
      if [ -n "$NESTED" ]; then export XDG_SESSION_TYPE=wayland; fi
      case $DESKTOP in
        LXDE) export XDG_MENU_PREFIX=lxde- ;;
        lxqt) export XDG_MENU_PREFIX=lxqt- ;;
        cinnamon*) export XDG_CURRENT_DESKTOP=X-Cinnamon ;;
        plasma) export KDE_FULL_SESSION=true KDE_SESSION_VERSION=5 ;;
        plasmax11) export KDE_FULL_SESSION=true KDE_SESSION_VERSION=6 XDG_MENU_PREFIX=plasma- ;;
      esac ;;
  esac
  if [ -n "${SLIP_SOFTWARE_GL:-}" ]; then export LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe; fi
  # Whether anything but the CPU draws here.
  if [ -z "${SLIP_CPU_DRAWS:-}" ]; then
    SLIP_CPU_DRAWS=1
    if [ -z "${SLIP_SOFTWARE_GL:-}" ]; then
      for node in /dev/dri/renderD*; do
        if [ -r "$node" ] && has_3d "/sys/class/drm/${node##*/}/device"; then SLIP_CPU_DRAWS=; fi
      done
    fi
    export SLIP_CPU_DRAWS
  fi
  if [ "$DESKTOP" = kde ] && ! ls /dev/dri/renderD* >/dev/null 2>&1; then
    # One line, as the viewer shows only the last.
    echo "KDE cannot share its screen with this graphics card (no /dev/dri/renderD*). In a virtual machine, set the display to VirtIO-GPU. Elsewhere, 'sudo modprobe vgem' may help, but is slower." >&2
    exit 1
  fi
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
      swap=(bwrap --dev-bind / / --dev-bind "$need" "$node")
      # In there, root's files seem to be nobody's, and KWin only starts Xwayland in a folder of root or its own.
      if [ -d /tmp/.X11-unix ]; then swap+=(--perms 1777 --tmpfs /tmp/.X11-unix); fi
      swap+=(--)
    fi
    if ! { [ -r "$need" ] && [ -w "$need" ]; }; then
      echo "KDE cannot share its screen, because $(id -un) may not use the graphics device $need." >&2
      echo "Allow it with: sudo usermod -aG $(stat -c %G "$need") $(id -un)   then log out and in again." >&2
      exit 1
    fi
    break # KWin uses the first one too.
  done
  user_dir=/run/user/$(id -u)
  # A desktop that runs holds a lock beside its socket. COSMIC, or one that crashed, leaves the socket behind.
  open=()
  for f in "$user_dir"/wayland-*; do
    [ -S "$f" ] || continue
    if [ -O "$f" ] && [ -f "$f.lock" ] && have flock && flock -n "$f.lock" rm -f "$f"; then continue; fi
    open+=("$f")
  done
  export SLIP_USER_SESSION=
  # A desktop that is open already has started the user's programs.
  export SLIP_AUTOSTART=1
  if [ ${#open[@]} != 0 ] || XDG_RUNTIME_DIR=$user_dir systemctl --user is-active -q graphical-session.target 2>/dev/null; then SLIP_AUTOSTART=; fi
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
  # Sessions started and ended in quick succession make systemd refuse. X11 desktops lose nothing but sound without.
  systemctl --user reset-failed pipewire.service pipewire.socket wireplumber.service 2>/dev/null || true
  systemctl --user start pipewire.service wireplumber.service || [ "$XDG_SESSION_TYPE" = x11 ]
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
# The programs that the user or the system wants in every session. KDE and GNOME leave them to systemd, which cannot start
# them in a session apart from its own. The other desktops do this themselves. The rules are those of systemd.
autostart() {
  [ -n "$SLIP_AUTOSTART" ] && [ -z "${SLIP_APP:-}" ] && have gio || return 0
  local dirs dir f name seen=' ' only not try condition schema key
  entry() { awk -v key="$1" '/^\[/ { on = $0 == "[Desktop Entry]" } on && index($0, key "=") == 1 { print substr($0, length(key) + 2); exit }' "$f"; }
  # Whether one of these names, separated by semicolons, is this desktop's.
  names_us() { local n; for n in ${1//;/ }; do [[ ":$XDG_CURRENT_DESKTOP:" != *":$n:"* ]] || return 0; done; return 1; }
  IFS=: read -ra dirs <<<"${XDG_CONFIG_HOME:-$HOME/.config}:${XDG_CONFIG_DIRS:-/etc/xdg}"
  for dir in "${dirs[@]}"; do
    for f in "$dir"/autostart/*.desktop; do
      name=${f##*/}
      # The user's own file of the same name replaces the system's.
      if [ ! -r "$f" ] || [[ $seen == *" $name "* ]]; then continue; fi
      seen+="$name "
      if [ "$(entry Hidden)" = true ] || [ "$(entry X-GNOME-Autostart-enabled)" = false ]; then continue; fi
      # Parts of the desktop itself.
      if [ "$(entry X-systemd-skip)" = true ] || [ "$(entry X-GNOME-HiddenUnderSystemd)" = true ] ||
        [ -n "$(entry X-GNOME-Autostart-Phase)" ]; then continue; fi
      only=$(entry OnlyShowIn) not=$(entry NotShowIn) try=$(entry TryExec)
      if [ -n "$only" ] && ! names_us "$only"; then continue; fi
      if names_us "$not"; then continue; fi
      if [ -n "$try" ] && ! have "$try"; then continue; fi
      condition=$(entry AutostartCondition)
      case $condition in
        "GSettings "*) read -r _ schema key <<<"$condition"; [ "$(gsettings get "$schema" "$key" 2>/dev/null)" = true ] || continue ;;
        "if-exists "*) [ -e "${XDG_CONFIG_HOME:-$HOME/.config}/${condition#* }" ] || continue ;;
        "unless-exists "*) [ ! -e "${XDG_CONFIG_HOME:-$HOME/.config}/${condition#* }" ] || continue ;;
      esac
      condition=$(entry X-KDE-autostart-condition)
      if [ -n "$condition" ] && have kde-systemd-start-condition && ! kde-systemd-start-condition --condition "$condition"; then continue; fi
      echo "starting $name"
      gio launch "$f" &
    done
  done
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
  # Window managers draw once per tick of the server's clock, 60 Hz by default. What is not done in time waits for the next
  # tick, so many of them lose less. The host limits what is sent.
  local tick=(); Xvfb -help 2>&1 | grep -q -- -fakescreenfps && tick=(-fakescreenfps 480)
  Xvfb "${tick[@]}" -displayfd 5 -screen 0 "${SLIP_MAX_SIZE:-7680x4320}x24" -auth "$XAUTHORITY" -nolisten tcp -dpi 96 \
    5>"$SLIP_DIR/display" >"$LOGS/xvfb" 2>&1 &
  for _ in $(seq 40); do n=$(cat "$SLIP_DIR/display"); [ -n "$n" ] && break; sleep 0.25; done
  [ -n "$n" ] || { echo "Xvfb did not start:" >&2; tail -5 "$LOGS/xvfb" >&2; exit 1; }
  export DISPLAY=:$n
  xauth -q add "$DISPLAY" . "$cookie" 2>/dev/null
}

# Without a GPU, Mesa copies pictures five times faster if the shader reads its coordinates in one certain way, and
# KWin's do not: they must be put together from single values. Swapping them twice does it, and costs nothing. Mesa
# can replace shaders by the hash of their text and also write down the ones it gets, so the same shaders are put
# another way here. New ones, after an update of KWin, get faster from the next session on.
kwin_shaders() {
  local seen=${XDG_CACHE_HOME:-$HOME/.cache}/slip-host/kwin-shaders to=$SLIP_DIR/shaders f text on share
  share=${SLIP_SHADERS:-/usr/share/slip-host/kwin-shaders}
  mkdir -p "$seen" "$to"; find "$seen" -type f -mtime +90 -delete
  for f in "$seen"/VS_*.glsl "$share"/VS_*.glsl; do
    if grep -qs '^out vec2 texcoord0;$' "$f"; then
      sed 's/^out vec2 texcoord0;$/&\nout vec2 slipcoord;/; s/^    texcoord0 = texcoord.st;$/&\n    slipcoord = texcoord.ts;/' \
        "$f" >"$to/${f##*/}"
    fi
  done
  for f in "$seen"/FS_*.glsl "$share"/FS_*.glsl; do
    [ -s "$f" ] || continue
    text=$(<"$f")
    # Only those that do nothing but copy, with some transparency at most.
    case $text in
      *"#define TRAIT_MAP_TEXTURE 1"*) on=$(grep -cE '^#define TRAIT_(UNIFORM|ADJUST|TRANSFORM|MAP_EXTERNAL|MAP_MULTI|ROUNDED|BORDER)[A-Z_]* 1$' "$f" || true)
        [ "$on" = 0 ] || continue; on=$(grep -c '^#define TRAIT_MODULATE 1$' "$f" || true) ;;
      *TRAIT_*|*encodingToNits*|*sdfRounded*|*adjustSaturation*|*sampler1*|*yuvToRgb*|*samplerExternal*|*converter*) continue ;;
      *"result = texture(sampler, texcoord0);"*) on=$(grep -c '^uniform vec4 modulation;$' "$f" || true) ;;
      *) continue ;;
    esac
    {
      grep -m1 '^#version' "$f"; if grep -qm1 '^#version.* es' "$f"; then printf 'precision highp float;\nprecision highp sampler2D;\n'; fi
      printf 'uniform sampler2D sampler;\nin vec2 slipcoord;\nout vec4 fragColor;\n'
      if [ "$on" = 0 ]; then printf 'void main() { fragColor = texture(sampler, slipcoord.yx); }\n'
      else printf 'uniform vec4 modulation;\nvoid main() { fragColor = texture(sampler, slipcoord.yx) * modulation; }\n'; fi
    } >"$to/${f##*/}"
  done
  # Mesa also takes a slower path while the drawing time is being measured.
  export KWIN_NO_TIMER_QUERY=1 MESA_SHADER_DUMP_PATH=$seen MESA_SHADER_READ_PATH=$to
}

# These make desktops draw faster where the CPU does it. They are for the window managers only.
gnome_gl=${SLIP_GNOME_GL:-/usr/lib/slip-host/libslip_gnome_gl.so} # GNOME and Cinnamon
kwin_gl=${SLIP_KWIN_GL:-/usr/lib/slip-host/libslip_kwin_gl.so}
smithay_gl=${SLIP_SMITHAY_GL:-/usr/lib/slip-host/libslip_smithay_gl.so} # COSMIC and niri

# faster PROGRAM LIBRARY: the session starts its window manager by itself, by name. So this name leads here first.
faster() {
  local real; real=$(command -v "$1") || return 0
  [ -n "${SLIP_CPU_DRAWS:-}" ] && [ -r "$2" ] || return 0
  mkdir -p "$SLIP_DIR/bin"
  printf '#!/bin/bash\nLD_PRELOAD=%q exec %q "$@"\n' "$2" "$real" >"$SLIP_DIR/bin/$1"
  chmod +x "$SLIP_DIR/bin/$1"; export PATH=$SLIP_DIR/bin:$PATH
}

if [ -n "$SLIP_USER_SESSION" ]; then
  dbus-update-activation-environment --systemd XDG_CURRENT_DESKTOP XDG_SESSION_TYPE XDG_SESSION_DESKTOP 2>/dev/null
fi
desktop= # The program that ends when the user logs out.
case $DESKTOP in
  kde)
    # Qt programs wake the portal as they start. KWin must not: the portal would run before there is
    # anything to draw on, and without its KDE part.
    if [ -n "$SLIP_USER_SESSION" ]; then
      systemctl --user stop xdg-desktop-portal.service plasma-xdg-desktop-portal-kde.service 2>/dev/null || true
    fi
    # The portal only accepts an app whose Exec program exists. KWin reads this file for whether the host may add
    # screens, and does not look again for a while, so it must be there before KWin starts.
    data=${XDG_DATA_HOME:-$HOME/.local/share}/applications; mkdir -p "$data"
    printf '[Desktop Entry]\nType=Application\nName=Slipstream Host\nExec=%s\nNoDisplay=true\nX-KDE-Wayland-Interfaces=zkde_screencast_unstable_v1\n' \
      "$(command -v "$HOST")" > "$data/io.github.slipstream.Host.desktop"
    before=$(ls /tmp/.X11-unix 2>/dev/null || true)
    (
      if [ -n "${SLIP_CPU_DRAWS:-}" ]; then
        kwin_shaders
        if [ -r "$kwin_gl" ]; then export LD_PRELOAD=$kwin_gl; fi
      fi
      export QT_NO_XDG_DESKTOP_PORTAL=1 KWIN_COMPOSE=${KWIN_COMPOSE:-O2}
      exec kwin_wayland --virtual --width "${SIZE%x*}" --height "${SIZE#*x}" --no-lockscreen --xwayland --socket $SOCKET
    ) >"$LOGS/kwin" 2>&1 &
    wait_wayland kwin
    # KWin starts Xwayland once a program connects here, but tells this address only to programs it starts itself.
    # KWin 6.8 opens a second one for its own use, which does not start Xwayland, so the oldest is right.
    for x in $(ls -tr /tmp/.X11-unix 2>/dev/null); do
      if [ -O "/tmp/.X11-unix/$x" ] && ! grep -qx "$x" <<<"$before"; then
        export DISPLAY=:${x#X}; XAUTHORITY=$(ls -t "$XDG_RUNTIME_DIR"/xauth_* 2>/dev/null | head -1)
        if [ -n "$XAUTHORITY" ]; then export XAUTHORITY; else unset XAUTHORITY; fi
        break
      fi
    done
    if [ -z "$SLIP_USER_SESSION" ]; then stop_service org.freedesktop.portal.Desktop; fi
    share_env
    # This desktop exists to be shared, and starting it is the consent, so nobody has to click a dialog in it.
    gdbus call --session --dest org.freedesktop.impl.portal.PermissionStore \
      --object-path /org/freedesktop/impl/portal/PermissionStore \
      --method org.freedesktop.impl.portal.PermissionStore.SetPermission \
      kde-authorized true remote-desktop io.github.slipstream.Host "['yes']" >/dev/null
    if [ -z "${SLIP_APP:-}" ] && have plasmashell; then
      kbuildsycoca6 >"$LOGS/sycoca" 2>&1 || true
      start plasmashell plasmashell
      # Programs look for the panel's tray only once.
      (gdbus wait --session --timeout 10 org.kde.StatusNotifierWatcher; autostart) >"$LOGS/autostart" 2>&1 &
    fi ;;
  gnome)
    # No screen yet: the host adds a virtual one of the size the viewer wants.
    # GNOME wakes the portal while it starts, which only works in an announced session.
    if [ -n "$SLIP_USER_SESSION" ]; then WAYLAND_DISPLAY=$SOCKET share_env; fi
    faster gnome-shell "$gnome_gl"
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
    done
    autostart >"$LOGS/autostart" 2>&1 ;;
  *)
    for p in Xvfb xauth mcookie; do have $p || { echo "$p is needed for X11 desktops" >&2; exit 1; }; done
    start_x
    if [ -n "$NESTED" ]; then
      before=$(cd "$XDG_RUNTIME_DIR" && ls -d wayland-* 2>/dev/null || true)
      read -ra command <<<"$(from_xsession Exec)"
      # Its own script hands over to a service that would not know about the X11 screen.
      if [ "$DESKTOP" = niri ]; then command=(niri); fi
      # COSMIC's script stops without the user's own service manager. This is what it would have set.
      if [ "$DESKTOP" = cosmic ] && [ -z "$SLIP_USER_SESSION" ] && have cosmic-session; then
        command=(env GDK_BACKEND=wayland,x11 MOZ_ENABLE_WAYLAND=1 "QT_QPA_PLATFORM=wayland;xcb" QT_QPA_PLATFORMTHEME=cosmic
          _JAVA_AWT_WM_NONREPARENTING=1 DCONF_PROFILE=/usr/share/dconf/profile/cosmic cosmic-session)
      fi
      faster cosmic-comp "$smithay_gl"; faster niri "$smithay_gl"
      # For COSMIC, and for everything built on wlroots. The latter draws faster by itself than through OpenGL here.
      start desktop env COSMIC_BACKEND=winit COSMIC_DATA_CONTROL_ENABLED=1 \
        WLR_BACKENDS=x11 WLR_RENDERER=${WLR_RENDERER:-pixman} "${command[@]}"
      desktop=$!
      SOCKET=
      for _ in $(seq 80); do
        for f in "$XDG_RUNTIME_DIR"/wayland-*; do
          if [ -S "$f" ] && ! grep -qx "${f##*/}" <<<"$before"; then SOCKET=${f##*/}; fi
        done
        [ -z "$SOCKET" ] || break; sleep 0.25
      done
      [ -n "$SOCKET" ] || { echo "$DESKTOP did not start:" >&2; tail -20 "$LOGS/desktop" >&2; exit 1; }
      export WAYLAND_DISPLAY=$SOCKET SLIP_NESTED=1
      (unset DISPLAY XAUTHORITY; share_env) # The X11 screen behind it is no place for programs.
    else share_env; fi
    if [ -n "$NESTED" ]; then :
    elif [ -z "${SLIP_APP:-}" ]; then
      case $DESKTOP in
        xfce) start xfce xfce4-session ;;
        mate) start mate mate-session ;;
        *) faster cinnamon "$gnome_gl"
          read -ra command <<<"$(from_xsession Exec)"; start desktop "${command[@]}" ;;
      esac
      desktop=$!
    else
      for wm in xfwm4 marco openbox; do if have $wm; then start $wm $wm; break; fi; done
    fi
    sleep 1 ;;
esac
if [ -n "${SLIP_APP:-}" ]; then start app bash -c "$SLIP_APP"; fi
"$HOST" "$@" &
host=$! begun=$SECONDS status=0
wait -n $host $desktop || status=$?
if kill -0 $host 2>/dev/null; then
  # The desktop's own program ended: the user logged out. One that ends at once only started others.
  if [ $((SECONDS - begun)) -ge 4 ]; then exit 0; fi
  status=0; wait $host || status=$?
fi
exit $status

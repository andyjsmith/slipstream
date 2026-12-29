# Runs the script on the input in the remote session of alice, as root. KDE's session has a /tmp of its own, in parts.
P=$(pgrep -u alice -x 'plasmashell|xfwm4|gnome-shell' | head -1); mapfile -t E < <(tr '\0' '\n' < /proc/$P/environ | grep -E '^(HOME|XDG_[A-Z_]*|WAYLAND_DISPLAY|DISPLAY|DBUS_SESSION_BUS_ADDRESS|XAUTHORITY)=')
has() { printf '%s\n' "${E[@]}" | grep -q "^$1="; }
R=/run/user/$(id -u alice); has XDG_RUNTIME_DIR || E+=("XDG_RUNTIME_DIR=$R"); R=$(printf '%s\n' "${E[@]}" | sed -n 's/^XDG_RUNTIME_DIR=//p')
if ! pgrep -u alice -x xfwm4 >/dev/null && ! has WAYLAND_DISPLAY; then E+=("WAYLAND_DISPLAY=$(ls $R | grep -E '^wayland-[0-9]+$' | tail -1)"); fi
if ! has DISPLAY; then X=$(ls /proc/$P/root/tmp/.X11-unix 2>/dev/null | sed 's/X/:/' | head -1); [ -z "$X" ] || E+=("DISPLAY=$X"); fi
exec nsenter -t $P -m runuser -u alice -- env LANG=C.UTF-8 "${E[@]}" bash -c "$(cat)"

export XDG_CURRENT_DESKTOP=KDE XDG_SESSION_TYPE=wayland WAYLAND_DISPLAY=wl-t
mkdir -p ~/.config/xdg-desktop-portal ~/.local/share/applications; printf '[preferred]\ndefault=kde\n' > ~/.config/xdg-desktop-portal/portals.conf
printf '[Desktop Entry]\nType=Application\nName=RD Test\nExec=true\n' > ~/.local/share/applications/org.rdtest.Host.desktop
pipewire >/tmp/pw 2>&1 & sleep 0.4; ${LIVE:+env WIREPLUMBER_DEBUG=s-linking:4,s-node:4,wp-si:3} wireplumber >/tmp/wp 2>&1 &
WAYLAND_DISPLAY= kwin_wayland --virtual --width 1920 --height 1080 --no-lockscreen --socket wl-t >/tmp/k 2>&1 &
for i in $(seq 40); do [ -S $XDG_RUNTIME_DIR/wl-t ] && break; sleep 0.25; done; sleep 1.5
dbus-update-activation-environment XDG_CURRENT_DESKTOP WAYLAND_DISPLAY XDG_SESSION_TYPE
dbus-send --session --print-reply --dest=org.kde.KWin /KWin org.kde.KWin.supportInformation | grep -iE "Compositing is|Compositing Type|OpenGL renderer|GL version string|^Qt Version" | head
foot -o colors.background=1e1e24 bash -c 'for i in $(seq 40); do echo "$i $RANDOM the quick brown fox jumps over the lazy dog { return foo(bar, baz); }"; done; while [ ! -e /tmp/go ]; do sleep 0.2; done; while :; do echo "$RANDOM $RANDOM the quick brown fox jumps over the lazy dog { return foo(bar, baz); }"; sleep 0.004; done' >/tmp/foot 2>&1 &
[ -n "$LIVE" ] && bash /s/live.sh >&2 &
sleep 1; python3 /s/cap.py || { echo "-- kwin log"; grep -iE "screencast|scene|fail|error" /tmp/k | tail -12; tail -3 /tmp/k; echo "-- foot"; tail -3 /tmp/foot; }

echo "-- pwlog"; tail -4 /tmp/pw; tail -6 /tmp/wp; pw-cli ls Node 2>/dev/null | grep -E "id |node.name|media.class" | head -12
[ -n "$KWIN_LOG_PERFORMANCE_DATA" ] && { pkill kwin_wayland; sleep 0.5; python3 /s/perf.py; ls ~ | head; }

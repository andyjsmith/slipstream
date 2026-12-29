# In the viewer's container: a screen with a window manager, and the viewer
Xvfb :7 -screen 0 1600x1000x24 >/dev/null 2>&1 & sleep 1; export DISPLAY=:7 HOME=/tmp/h; mkdir -p /tmp/h; openbox >/dev/null 2>&1 & sleep .5
/t/release/slip-viewer "$1" --accept-new --no-gpu --stats 2>&1 | stdbuf -oL tr '\r' '\n' > /o/viewer.log; sleep 600

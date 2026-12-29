#!/bin/bash
# Tests this build on real desktops, to run before a release: test-desktops.sh [gnome|kde|xfce|windows]...
# For each: connecting, text, an image and files on the clipboard both ways, dropped files, the frame rate of an
# animation that fills the screen, and what is left after disconnecting. On KDE also the clipboard of X11 programs.
#
# Needs test machines, one folder for each: Linux (Fedora with the three desktops) and Windows. ~/.config/slipstream-test
# names them as LINUX=FOLDER and WINDOWS=FOLDER. In each: `x COMMAND` runs a command there (with sudo on Linux),
# `ps` a PowerShell script from its input, `cpin FILE...` copies to C:\bench, `net` is the container that is in the
# machine's network, `host` its address there, `user` and `pw` an account.
cd "$(dirname "$0")/.." || exit; HERE=$PWD/scripts/desktops; . ~/.config/slipstream-test || exit
LEAST_FPS=${LEAST_FPS:-57}; O=$(mktemp -d); V=slip-test-viewer; BAD=0 GOOD=0
trap 'docker rm -f $V >/dev/null 2>&1; echo "Logs and pictures: $O"' EXIT
if [ -z "$NO_BUILD" ]; then
  scripts/dev.sh cargo build --release -q --locked -p slip-host -p slip-viewer -p slip-gnome-gl -p slip-kwin-gl -p slip-smithay-gl || exit
fi
docker image inspect slip-test-viewer >/dev/null 2>&1 || docker build -q -t slip-test-viewer -f "$HERE/viewer.Dockerfile" "$HERE" >/dev/null || exit

ok() { printf 'ok    %-8s %s\n' "$D" "$1"; GOOD=$((GOOD + 1)); }
bad() { printf 'FAIL  %-8s %s\n' "$D" "$1"; BAD=$((BAD + 1)); }
same() { if [ -n "$2" ] && [ "$2" = "$3" ]; then ok "$1"; else bad "$1: '$2' is not '$3'"; fi; }
viewer() { docker exec -e DISPLAY=:7 -e HOME=/tmp/h $V bash -c "$1"; }
# In the remote session, on Linux.
there() { printf '%s' "$1" | (cd "$M" && N= timeout 40 ./x 'sudo bash /tmp/slip-test/in-session.sh'); }
until_true() { for _ in $(seq "$1"); do "${@:2}" && return; sleep .3; done; return 1; }
log_has() { grep -q "$1" "$O/$D/viewer.log" 2>/dev/null; }

connect() {
  docker rm -f $V >/dev/null 2>&1; mkdir -p "$O/$D"
  docker run -d --rm --init --name $V --net "container:$(cat "$M/net")" --shm-size 1g -v slip-target:/t:ro -v "$HERE:/s:ro" -v "$O/$D:/o" \
    -e SLIP_PASSWORD="$(cat "$M/pw")" slip-test-viewer bash /s/viewer.sh "slip://$(cat "$M/user")@$(cat "$M/host")" >/dev/null
  until_true 100 log_has '^screen 0: [1-9]' && ok "connected" && return
  bad "no picture: $(tail -2 "$O/$D/viewer.log" | cut -c1-200)"; return 1
}

FILES="cd /tmp/c && cat 'a b.txt' dir/big | md5sum"
# Reads a list of files and prints a checksum over the contents.
LIST="tr -d '\\r' | sed 's#^file://##; s#%20# #g' | while read -r f; do if [ -d \"\$f\" ]; then cat \"\$f/big\"; else cat \"\$f\"; fi; done | md5sum"
drop() {
  viewer 'cd /tmp/c; (GSK_RENDERER=cairo GDK_BACKEND=x11 python3 /s/drag-source.py "/tmp/c/a b.txt" /tmp/c/dir >/tmp/src.log 2>&1 &); sleep 2
    W=$(xdotool search --name "^source$" | tail -1); xdotool windowmove $W 1200 100 windowraise $W; sleep .5; xdotool mousemove 1350 300; sleep .3; xdotool mousedown 1
    for i in 1340 1330 1310 1250 1150 1000 700 500 400; do xdotool mousemove $i 400; sleep .1; done; xdotool mouseup 1; sleep 4; pkill -f drag-source'
}
frames() { # median of the frames per second that the viewer showed in the last seconds
  local n; n=$(grep -aoE 'screen 0: [0-9]+ FPS' "$O/$D/viewer.log" | tail -7 | grep -oE ' [0-9]+ ' | tr -d ' ' | sort -n | sed -n 4p)
  viewer 'import -window root /o/animation.png'
  if [ "${n:-0}" -ge "$LEAST_FPS" ]; then ok "animation: $n FPS"; else bad "animation: ${n:-0} FPS, less than $LEAST_FPS"; fi
}
goodbye() { # the viewer has to end, and the host has to notice why
  viewer 'xdotool search --onlyvisible --class slip windowquit'; sleep 1
  docker rm -f $V >/dev/null 2>&1
}

linux() {
  D=$1 M=$LINUX
  tar -C "$HERE" -c . | (cd "$M" && N= ./x 'sudo rm -rf /tmp/slip-test; mkdir /tmp/slip-test; tar -x -C /tmp/slip-test')
  docker run --rm -v slip-target:/t:ro slip-dev sh -c 'mkdir /b; cp /t/release/slip-host /t/release/libslip_*.so /b; strip /b/slip-host; tar -C /b -c .' \
    | (cd "$M" && N= ./x 'mkdir -p /tmp/slip-test/new; tar -x -C /tmp/slip-test/new; sudo bash /tmp/slip-test/start.sh '"$1") >"$O/start-$D.log" 2>&1
  connect || return
  local make='mkdir -p /tmp/c/dir; cd /tmp/c; [ -e img.png ] || { head -c 21600000 /dev/urandom | magick -size 3000x2400 -depth 8 rgb:- img.png; head -c 5000000 /dev/urandom > dir/big; printf "file:///tmp/c/a%%20b.txt\r\nfile:///tmp/c/dir\r\n" > list; }; echo "hello ü $RANDOM" > t; echo "one $RANDOM" > "a b.txt"'
  viewer "$make"; there "$make"
  # A new GNOME session shows all windows, and none of them has the clipboard then.
  sleep 2; viewer "xdotool mousemove 700 500 click 1"; sleep 1
  local t='text/plain;charset=utf-8' cp='wl-copy -t' ps='wl-paste -n -t'
  [ "$D" != xfce ] || { t=UTF8_STRING cp='xclip -selection clipboard -i -t' ps='xclip -selection clipboard -o -t'; }
  local vcp='xclip -selection clipboard -i -t' vps='timeout 10 xclip -selection clipboard -o -t'
  put() { $1 "cd /tmp/c; $2 '$3' < $4 >/dev/null 2>&1"; sleep "$5"; }
  put viewer "$vcp" UTF8_STRING t 1.5; same "text, viewer to host" "$(viewer 'md5sum < /tmp/c/t')" "$(there "timeout 10 $ps '$t' | md5sum")"
  put viewer "$vcp" image/png img.png 3; same "image of 21 MB, viewer to host" "$(viewer 'md5sum < /tmp/c/img.png')" "$(there "timeout 10 $ps image/png | md5sum")"
  put viewer "$vcp" text/uri-list list 3; same "files, viewer to host" "$(viewer "$FILES")" "$(there "timeout 10 $ps text/uri-list | $LIST")"
  put there "$cp" "$t" t 1.5; same "text, host to viewer" "$(there 'md5sum < /tmp/c/t')" "$(viewer "$vps UTF8_STRING | md5sum")"
  put there "$cp" image/png img.png 3; same "image of 21 MB, host to viewer" "$(there 'md5sum < /tmp/c/img.png')" "$(viewer "$vps image/png | md5sum")"
  put there "$cp" text/uri-list list 3; same "files, host to viewer" "$(there "$FILES")" "$(viewer "$vps text/uri-list | $LIST")"
  if [ "$D" = kde ]; then
    # X11 programs only see the clipboard while one of them has the focus.
    there '(setsid env -u WAYLAND_DISPLAY GDK_BACKEND=x11 xfce4-terminal --disable-server --title=x11 -e "bash -c \"sleep 8; xclip -selection clipboard -o -t UTF8_STRING > /tmp/c/x; sleep 1\"" >/dev/null 2>&1 &); sleep 3'
    put viewer "$vcp" UTF8_STRING t 7; same "text, viewer to an X11 program" "$(viewer 'md5sum < /tmp/c/t')" "$(there 'md5sum < /tmp/c/x')"
  fi
  there 'rm -rf ~/Downloads/dir ~/Downloads/a\ b*'; drop
  same "dropped files" "$(viewer "$FILES")" "$(there "cd ~/Downloads && cat 'a b.txt' dir/big | md5sum")"
  there '(MOZ_ENABLE_WAYLAND='"$([ "$D" = xfce ] && echo 0 || echo 1)"' setsid timeout 20 firefox --no-remote --profile $(mktemp -d) --kiosk file:///tmp/slip-test/animation.html >/dev/null 2>&1 &)'; sleep 16
  frames; goodbye
  (cd "$M" && ./x 'pgrep -u '"$(cat "$M/user")"' -x "plasmashell|gnome-shell|xfwm4" >/dev/null') && ok "programs go on without a viewer" || bad "the session is gone after disconnecting"
  (cd "$M" && ./x 'sudo sh -c "cat /run/slipstream/*/log"') > "$O/$D/host.log" 2>&1
}

windows() {
  D=windows M=$WINDOWS
  [ -n "$NO_BUILD" ] || scripts/windows.sh host > "$O/build-windows.log" 2>&1 || { bad "the host does not build"; return; }
  cp dist/slip-host.exe "$O/slip-test-host.exe"; (cd "$M" && ./cpin "$O/slip-test-host.exe" "$HERE/clipboard.ps1" "$HERE/animation.html") || { bad "cannot copy the host there"; return; }
  (cd "$M" && ./ps) > "$O/start-$D.log" 2>&1 <<'P'
Stop-Service Slipstream -ea 0; Get-Process slip-host -ea 0 | Stop-Process -Force; sleep 1
Copy-Item C:\bench\slip-test-host.exe 'C:\Program Files\Slipstream\Host\slip-host.exe' -Force; Start-Service Slipstream
New-Item -ItemType Directory -Force C:\bench\c\dir | Out-Null; $b=New-Object byte[] 5000000; (New-Object Random).NextBytes($b); [IO.File]::WriteAllBytes('C:\bench\c\dir\big',$b); "one $(Get-Random)" | Set-Content 'C:\bench\c\a b.txt'
P
  connect || return
  # Runs at the screen, as services have no clipboard.
  screen() { (cd "$M" && printf '%s' '[Console]::OutputEncoding=[Text.Encoding]::UTF8; Remove-Item C:\bench\out.txt -ea 0; $a=New-ScheduledTaskAction -Execute powershell -Argument "-sta -windowstyle hidden -ExecutionPolicy Bypass -File C:\bench\clipboard.ps1 '"$1"'"; Register-ScheduledTask sliptest -Action $a -Principal (New-ScheduledTaskPrincipal -UserId '"$(cat "$M/user")"' -LogonType Interactive) -Force | Out-Null; Start-ScheduledTask sliptest; for($i=0;$i -lt 75;$i++){ sleep -m 200; if((Get-ScheduledTask sliptest).State -eq "Ready"){break} }; Get-Content -Encoding utf8 C:\bench\out.txt -ea 0' | ./ps | tr -d '\r'); }
  viewer 'mkdir -p /tmp/c/dir; cd /tmp/c; magick -size 1200x700 xc:blue -fill yellow -draw "rectangle 0,0 90,90" i.png; echo "one $RANDOM" > "a b.txt"; head -c 5000000 /dev/urandom > dir/big; printf "hello ü $RANDOM" > t; printf "file:///tmp/c/a%%20b.txt\r\nfile:///tmp/c/dir\r\n" > list'
  viewer 'cd /tmp/c; xclip -selection clipboard -i -t UTF8_STRING t >/dev/null 2>&1'; sleep 1.5; same "text, viewer to host" "$(viewer 'cat /tmp/c/t')" "$(screen get | sed -n 's/^text: //p')"
  viewer 'cd /tmp/c; xclip -selection clipboard -i -t image/png i.png >/dev/null 2>&1'; sleep 1.5; same "image, viewer to host" "1200x700 255,255,0 0,0,255" "$(screen get | sed -n 's/^image: //p')"
  viewer 'cd /tmp/c; xclip -selection clipboard -i -t text/uri-list list >/dev/null 2>&1'; sleep 2; same "files, viewer to host" "$(viewer 'cd /tmp/c; md5sum "a b.txt" dir/big | cut -c1-32 | sort | xargs')" "$(screen get | sed -n 's/^file: //p' | sort | xargs)"
  local vps='timeout 10 xclip -selection clipboard -o -t'
  screen text >/dev/null; sleep 1; same "text, host to viewer" "from Windows ü" "$(viewer "$vps UTF8_STRING")"
  screen image >/dev/null; sleep 1.5; same "image, host to viewer" "1600x900 srgb(255,0,0) srgb(10,200,30)" "$(viewer "$vps image/png | magick - -depth 8 -format '%wx%h %[pixel:p{5,5}] %[pixel:p{1500,800}]' info:")"
  local sums; sums=$(screen files | sort | xargs); sleep 2; same "files, host to viewer" "$sums" "$(viewer "$vps text/uri-list | tr -d '\\r' | sed 's#^file://##; s#%20# #g' | while read -r f; do find \"\$f\" -type f -exec md5sum {} +; done | cut -c1-32 | sort | xargs")"
  echo 'Remove-Item -Recurse -Force "$env:USERPROFILE\Downloads\dir","$env:USERPROFILE\Downloads\a b*" -ea 0' | (cd "$M" && ./ps); drop
  same "dropped files" "$(viewer 'cd /tmp/c; md5sum "a b.txt" dir/big | cut -c1-32 | sort | xargs')" "$(echo 'Get-ChildItem "$env:USERPROFILE\Downloads\a b.txt","$env:USERPROFILE\Downloads\dir\big" | % { (Get-FileHash -Algorithm MD5 -LiteralPath $_.FullName).Hash.ToLower() }' | (cd "$M" && ./ps) | tr -d '\r' | sort | xargs)"
  screen animation >/dev/null; sleep 3; frames; goodbye
  echo 'Get-Content C:\ProgramData\Slipstream\host.log -Tail 200; Get-Process msedge -ea 0 | Stop-Process -Force; Unregister-ScheduledTask sliptest -Confirm:$false' | (cd "$M" && ./ps) > "$O/$D/host.log" 2>&1
}

for d in "${@:-gnome kde xfce windows}"; do for d in $d; do
  case $d in gnome | kde | xfce) linux "$d" ;; windows) windows ;; *) echo "unknown desktop: $d"; exit 2 ;; esac
done; done
if [ $BAD = 0 ] && [ $GOOD != 0 ]; then echo "All $GOOD checks passed."; else echo "$BAD failed."; exit 1; fi

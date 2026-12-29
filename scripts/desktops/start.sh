# start.sh gnome|kde|xfce: in the Linux machine, as root: the new host, and no session from before
D=$(dirname "$0"); systemctl stop slip-host gdm sddm plasmalogin 2>/dev/null; loginctl terminate-user alice 2>/dev/null; sleep 1; pkill -9 -u alice
mkdir -p /etc/slip-host /etc/systemd/system/slip-host.service.d; echo "$1" > /etc/slip-host/desktop
cp -f $D/new/slip-host /usr/bin/slip-host; cp -f $D/new/*.so /usr/lib/slip-host/; restorecon /usr/bin/slip-host 2>/dev/null
rm -f /etc/systemd/system/slip-host.service.d/*.conf; printf '[Service]\nEnvironment="SLIP_OPTIONS=--stats"\n' > /etc/systemd/system/slip-host.service.d/test.conf
rm -rf /tmp/c; chmod -R a+rX $D; systemctl daemon-reload; systemctl start slip-host

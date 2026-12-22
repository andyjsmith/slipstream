#!/bin/bash
# Lets viewers open virtual machines of this Proxmox node: slip://NODE/VMID. Installed as slip-proxmox.
set -euo pipefail

usage() {
    cat <<'EOF'
Usage: slip-proxmox on [--no-sound] VMID...
       slip-proxmox off VMID...
       slip-proxmox status

"on" adds a second display to each machine, next to Proxmox's own console, which keeps working. It takes effect the next
time the machine is started, not merely restarted from inside. Everybody with the right VM.Console may then open it:
  slip-viewer slip://root@pam@NODE/VMID
EOF
    exit "${1:-0}"
}

display='-display dbus,p2p=yes'
sound=',audiodev=slipaudio -audiodev dbus,id=slipaudio,out.frequency=48000 -device ich9-intel-hda,id=slipsound -device hda-duplex,audiodev=slipaudio'

# The machine's own extra arguments, without ours.
others() {
    local args
    args=$(qm config "$1" | sed -n 's/^args: //p')
    args=${args//"$display$sound"/}
    args=${args//"$display"/}
    echo "$args" | xargs -r
}

action=${1:-}
[ $# -gt 0 ] && shift
[ "$action" = -h ] || [ "$action" = --help ] && usage
command -v qm > /dev/null || { echo "This is not a Proxmox node." >&2; exit 1; }
case $action in
on)
    [ "${1:-}" = --no-sound ] && { sound=; shift; }
    [ $# -gt 0 ] || usage 1
    for id; do
        vga=$(qm config "$id" | sed -n 's/^vga: //p')
        case $vga in *virtio-gl*) echo "Machine $id has the display VirGL GPU, whose pictures cannot be shared. VirtIO-GPU works." >&2; exit 1 ;; esac
        old=$(others "$id")
        qm set "$id" --args "${old:+$old }$display$sound"
        case $vga in
        virtio | virtio,* | type=virtio | type=virtio,*) ;;
        *) echo "Tip: with the display VirtIO-GPU, machine $id reaches more than 33 pictures per second, and its screen follows the viewer's window:
  qm set $id --vga virtio,clipboard=vnc" ;;
        esac
        case $vga in *clipboard=vnc*) ;; *) echo "Tip: sharing the clipboard needs clipboard=vnc there, and spice-vdagent in the machine." ;; esac
        [ "$(qm status "$id")" = "status: stopped" ] || echo "Machine $id has to be shut down and started once."
    done
    ;;
off)
    [ $# -gt 0 ] || usage 1
    for id; do
        old=$(others "$id")
        if [ -n "$old" ]; then qm set "$id" --args "$old"; else qm set "$id" --delete args; fi
    done
    ;;
status)
    qm list | awk 'NR > 1 { print $1, $3, $2 }' | while read -r id state name; do
        if ! qm config "$id" | grep -q '^args: .*-display dbus,p2p=yes'; then ready="off"
        elif [ "$state" != running ]; then ready="on"
        elif tr '\0' ' ' < "/proc/$(cat "/run/qemu-server/$id.pid")/cmdline" | grep -q -- '-display dbus,p2p=yes'; then ready="on, ready"
        else ready="on after the next start"; fi
        printf '%-8s %-10s %-25s %s\n' "$id" "$state" "$name" "$ready"
    done
    ;;
*) usage 1 ;;
esac

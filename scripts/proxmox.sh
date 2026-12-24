#!/bin/bash
# Lets viewers open virtual machines of this Proxmox node: slip://NODE/VMID. Installed as slip-proxmox.
set -euo pipefail

usage() {
    cat <<'EOF'
Usage: slip-proxmox on [--no-sound] VMID...
       slip-proxmox off VMID...
       slip-proxmox check VMID...
       slip-proxmox status

"on" adds a second display to each machine, next to Proxmox's own console, which keeps working. It takes effect the next
time the machine is started, not merely restarted from inside. "check" looks for settings that make it slow or awkward. Everybody with the right VM.Console may then open it:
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

warn() { echo "Warning: machine $1 $2" >&2; }

# What works, but not well. Says how to change it, and changes nothing.
check() {
    local id=$1 config vga cpu guest query
    config=$(qm config "$id")
    setting() { sed -n "s/^$1: //p" <<<"$config"; }
    vga=$(setting vga) cpu=$(setting cpu)
    case $vga in
    virtio | virtio,* | type=virtio | type=virtio,*)
        case $vga in *clipboard=vnc*) ;; *) echo "Tip: sharing the clipboard needs clipboard=vnc in the display of machine $id, and spice-vdagent in it." ;; esac ;;
    *) warn "$id" "has the display '${vga:-default}', which shows at most 33 pictures per second and does not follow the viewer's window. VirtIO-GPU does better, with its driver in Windows:
  qm set $id --vga virtio,clipboard=vnc" ;;
    esac
    # Proxmox leaves the tablet out with SPICE displays, unless it is asked for.
    if [ "$(setting tablet)" = 0 ] || { [ -z "$(setting tablet)" ] && [[ $vga =~ ^(type=)?qxl ]]; }; then
        warn "$id" "has no USB tablet, so its mouse only knows movements. Slipstream adds one while it is in use. To always have one:
  qm set $id --tablet 1"
    fi
    case ${cpu#cputype=} in
    '' | kvm64* | qemu64* | x86-64-v2*) warn "$id" "has the CPU type '${cpu:-default}', which hides AVX2 and makes drawing slow. If it need not move to other kinds of nodes while running:
  qm set $id --cpu host" ;;
    esac
    [[ $(setting ostype) == win* ]] || return 0
    echo "Tip: Windows draws only about 40 pictures per second for this console. Slipstream's Windows host in the machine is much faster."
    case $vga in *virtio*) ;; *) return 0 ;; esac
    # Encoded, as this passes through two command lines. Older drivers call the service VioGpuSrv.
    query=$(iconv -t UTF-16LE <<'EOF' | base64 -w0
$ProgressPreference = 'SilentlyContinue'
$c = Get-ChildItem 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}' -ea 0 |
    % { Get-ItemProperty $_.PSPath -ea 0 } | ? { $_.DriverDesc -match 'VirtIO GPU' }
'driver=' + [bool]$c
'pointer=' + [bool]($c | ? { $_.HWCursor -eq 1 })
'resize=' + [bool](Get-Service vgpusrv, VioGpuSrv -ea 0 | ? { $_.Status -eq 'Running' })
EOF
    )
    guest=$(timeout 30 qm guest exec "$id" --timeout 20 -- powershell -NoProfile -EncodedCommand "$query" 2>/dev/null) || guest=
    if [[ $guest != *driver=* ]]; then
        echo "Tip: once machine $id runs with the QEMU guest agent, 'slip-proxmox check $id' can look at its display driver too."
        return 0
    fi
    if [[ $guest == *driver=False* ]]; then
        warn "$id" "lacks the VirtIO-GPU driver. Install it from the virtio-win disk."
        return 0
    fi
    [[ $guest != *pointer=False* ]] || warn "$id" "paints the mouse pointer into the picture, where it lags."
    [[ $guest != *resize=False* ]] || warn "$id" "does not run the VirtIO-GPU resolution service, so its screen does not follow the viewer's window."
    [[ $guest != *=False* ]] || echo "  How to change this: https://andyjsmith.github.io/slipstream/host/proxmox/#windows-vms"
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
        check "$id"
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
check)
    [ $# -gt 0 ] || usage 1
    for id; do check "$id"; done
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

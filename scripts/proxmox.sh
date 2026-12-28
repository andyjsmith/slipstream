#!/bin/bash
# Lets viewers open virtual machines of this Proxmox node: slip://NODE/VMID. Installed as slip-proxmox.
set -euo pipefail

# Colors only where somebody reads them.
colors() { [ -t "$1" ] && [ -z "${NO_COLOR:-}" ] && [ "${TERM:-dumb}" != dumb ]; }
bold='' dim='' green='' yellow='' cyan='' plain='' width=
if colors 1; then
    bold=$'\e[1m' dim=$'\e[2m' green=$'\e[32m' yellow=$'\e[33m' cyan=$'\e[36m' plain=$'\e[0m'
    width=$(tput cols 2>/dev/null) || width=80
    width=$((width > 100 ? 100 : width < 40 ? 40 : width))
fi

usage() {
    cat <<EOF
${bold}Usage:${plain} slip-proxmox ${cyan}on${plain} [--clipboard] [--no-sound] VMID...
       slip-proxmox ${cyan}off${plain} VMID...
       slip-proxmox ${cyan}check${plain} VMID...
       slip-proxmox ${cyan}tune${plain} VMID...
       slip-proxmox ${cyan}status${plain}

${cyan}on${plain}      adds a second display to each machine, next to Proxmox's own console, which keeps working. It takes effect
        the next time the machine is started, not merely restarted from inside. ${cyan}--clipboard${plain} also changes its display
        to one that shares the clipboard. SPICE viewers then no longer do.
${cyan}off${plain}     takes it away again.
${cyan}check${plain}   looks for settings that make a machine slow or awkward, and changes nothing.
${cyan}tune${plain}    changes two settings inside running Windows machines, through the QEMU guest agent. The mouse pointer is then
        drawn by the viewer, so it no longer lags, and Windows starts without Fast Startup, which halves the pictures
        per second. Both take effect once Windows was restarted.
${cyan}status${plain}  lists all machines.

Everybody with the right VM.Console may then open the machine:
  ${cyan}slip-viewer slip://root@pam@NODE/VMID${plain}
EOF
    exit "${1:-0}"
}

fail() {
    if colors 2; then printf '\e[1;31mError:\e[0m %s\n' "$1" >&2; else echo "Error: $1" >&2; fi
    exit 1
}

display='-display dbus,p2p=yes'
sound=',audiodev=slipaudio -audiodev dbus,id=slipaudio,out.frequency=48000 -device ich9-intel-hda,id=slipsound -device hda-duplex,audiodev=slipaudio'

# With Proxmox's setting for the clipboard, QEMU hands the mouse to the agent in the machine too. The agent ignores what
# comes from SPICE viewers, because QEMU does not say which screen that is for. So the mouse stays with the tablet.
mouse=' -set chardev.vdagent.mouse=off'

# The machine's own extra arguments, without ours.
others() {
    local args
    args=$(qm config "$1" | sed -n 's/^args: //p')
    args=${args//"$mouse"/}
    args=${args//"$display$sound"/}
    args=${args//"$display"/}
    echo "$args" | xargs -r
}

heading() { echo "${bold}Machine $1${plain}${2:+ ${dim}($2)${plain}}"; }
good() { echo "  ${green}$1${plain}"; }

# Tells of one thing: "Warning" or "Tip", what it is, and the command that changes it, if there is one. The host reads
# this too, for viewers: a line for each, with a tab before the command.
found=0 for_viewer=
tell() {
    found=$((found + 1))
    if [ -n "$for_viewer" ]; then
        printf '%s\t%s\n' "$2" "${3:-}"
        return
    fi
    local color=$yellow text="$1: $2"
    [ "$1" = Tip ] && color=$cyan
    [ -z "$width" ] || text=$(fold -s -w $((width - 4)) <<<"$text")
    text=${text//$'\n'/$'\n'    }
    echo "  ${color}${bold}$1:${plain}${text#"$1:"}"
    [ -z "${3:-}" ] || echo "    ${bold}$3${plain}"
}

# Whether Proxmox connects the agent of a machine with this display.
has_agent() { [[ $1 =~ ^(type=)?(virtio|qxl) ]] || [[ $1 == *clipboard=vnc* ]]; }

# What works, but not well. Changes nothing.
check() {
    local id=$1 config vga cpu guest
    # Viewers see the machine as it was started. Here, it is about what the settings say by now.
    config=$(qm config "$id" ${for_viewer:+--current 1})
    setting() { sed -n "s/^$1: //p" <<<"$config"; }
    vga=$(setting vga) cpu=$(setting cpu) found=0
    [ -n "$for_viewer" ] || heading "$id" "$(setting name)"
    case $vga in
    virtio | virtio,* | type=virtio | type=virtio,*)
        case $vga in *clipboard=vnc*) ;; *) tell Tip "The clipboard is not shared. That takes this setting, and spice-vdagent in the machine. SPICE viewers then no longer share theirs." "slip-proxmox on --clipboard $id" ;; esac ;;
    *) tell Warning "The display '${vga:-default}' shows at most 33 pictures per second and does not follow the viewer's window. VirtIO-GPU does better. Windows needs its driver." "slip-proxmox on --clipboard $id" ;;
    esac
    case ${cpu#cputype=} in
    '' | kvm64* | qemu64* | x86-64-v2*) tell Warning "The CPU type '${cpu:-default}' hides AVX2, which makes drawing slow. If the machine need not move to other kinds of nodes while running, use the node's own type." "qm set $id --cpu host" ;;
    esac
    # The rest is no news to viewers, or takes a program in the machine to find out.
    [ -z "$for_viewer" ] || return 0
    if [[ $(setting args) == *"$display"* ]]; then
        local fixed=
        [[ " $(setting args)" != *"$mouse"* ]] || fixed=1
        if [[ $vga == *clipboard=vnc* ]] && [ -z "$fixed" ]; then
            tell Warning "The mouse does not work in SPICE viewers, because of the clipboard setting. To correct this:" "slip-proxmox on $id"
        elif [ -n "$fixed" ] && ! has_agent "$vga"; then
            tell Warning "The machine will not start, because its display was changed since Slipstream was turned on. To correct this:" "slip-proxmox on $id"
        fi
    fi
    # Proxmox leaves the tablet out with SPICE displays, unless it is asked for.
    if [ "$(setting tablet)" = 0 ] || { [ -z "$(setting tablet)" ] && [[ $vga =~ ^(type=)?qxl ]]; }; then
        tell Warning "There is no USB tablet, so the mouse only knows movements. Slipstream adds one while it is in use. To always have one:" "qm set $id --tablet 1"
    fi
    [[ $(setting ostype) != win* ]] || check_windows "$id"
    [ "$found" -gt 0 ] || good "Nothing to improve."
}

# Runs the PowerShell script from the input inside a machine. Encoded, as this passes through two command lines.
in_windows() {
    local script
    script=$({ echo "\$ProgressPreference = 'SilentlyContinue'"; cat; } | iconv -t UTF-16LE | base64 -w0)
    timeout 30 qm guest exec "$1" --timeout 20 -- powershell -NoProfile -EncodedCommand "$script" 2>/dev/null
}

check_windows() {
    local id=$1
    tell Tip "Windows draws at most about 60 pictures per second for this console. Slipstream's Windows host in the machine is much faster."
    case $vga in *virtio*) ;; *) return 0 ;; esac
    # Older drivers call the service VioGpuSrv.
    guest=$(in_windows "$id" <<'EOF'
$p = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Power', 'HKLM:\SYSTEM\CurrentControlSet\Control\Power' -ea 0
'fullstart=' + !(($p.HiberbootEnabled -contains 1) -and ($p.HibernateEnabled -notcontains 0))
$c = Get-ChildItem 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}' -ea 0 |
    % { Get-ItemProperty $_.PSPath -ea 0 } | ? { $_.DriverDesc -match 'VirtIO GPU' }
'driver=' + [bool]$c
'pointer=' + [bool]($c | ? { $_.HWCursor -eq 1 })
'resize=' + [bool](Get-Service vgpusrv, VioGpuSrv -ea 0 | ? { $_.Status -eq 'Running' })
EOF
    ) || guest=
    if [[ $guest != *driver=* ]]; then
        tell Tip "Once the machine runs with the QEMU guest agent, this can look inside it too:" "slip-proxmox check $id"
        return 0
    fi
    local how="https://andyjsmith.github.io/slipstream/host/proxmox/#windows-vms"
    [[ $guest != *fullstart=False* ]] || tell Warning "Fast Startup is on. Once the machine was shut down and started again, Windows draws only about 40 pictures per second. To change this:" "slip-proxmox tune $id"
    if [[ $guest == *driver=False* ]]; then
        tell Warning "The VirtIO-GPU driver is missing. Install it from the virtio-win disk."
        return 0
    fi
    [[ $guest != *pointer=False* ]] || tell Warning "The mouse pointer is painted into the picture, where it lags. To let the viewer draw it:" "slip-proxmox tune $id"
    [[ $guest != *resize=False* ]] || tell Warning "The VirtIO-GPU resolution service does not run, so the screen does not follow the viewer's window. How to change this:" "$how"
}

tune() {
    local id=$1 guest
    heading "$id" "$(qm config "$id" | sed -n 's/^name: //p')"
    [[ $(qm config "$id" | sed -n 's/^ostype: //p') == win* ]] || { echo "  This is only for Windows machines."; return 0; }
    [ "$(qm status "$id")" = "status: running" ] || fail "Machine $id is not running."
    # Without the driver there is nothing to set, and no reason to touch the rest.
    guest=$(in_windows "$id" <<'EOF'
$ErrorActionPreference = 'Stop'
$c = Get-ChildItem 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}' -ea 0 |
    ? { (Get-ItemProperty $_.PSPath -ea 0).DriverDesc -match 'VirtIO GPU' }
if (!$c) { 'driver=False'; exit }
$c | % { Set-ItemProperty $_.PSPath HWCursor 1 -Type DWord }
Set-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Power' HiberbootEnabled 0 -Type DWord
'tuned=True'
EOF
    ) || guest=
    case $guest in
    *tuned=True*)
        good "The viewer draws the mouse pointer, and Fast Startup is off."
        echo "  ${yellow}${bold}Next:${plain} restart Windows."
        ;;
    *driver=False*) fail "The VirtIO-GPU driver is missing in machine $id. Install it from the virtio-win disk." ;;
    *) fail "Windows in machine $id did not answer. This takes the QEMU guest agent in Windows, and 'qm set $id --agent 1' before the machine is started." ;;
    esac
}

action=${1:-}
[ $# -gt 0 ] && shift
[ "$action" = -h ] || [ "$action" = --help ] && usage
command -v qm > /dev/null || fail "This is not a Proxmox node."
case $action in
on)
    clipboard='' wanted=$sound
    while [[ ${1:-} == --* ]]; do
        case $1 in
        --no-sound) wanted= ;;
        --clipboard) clipboard=1 ;;
        *) usage 1 ;;
        esac
        shift
    done
    [ $# -gt 0 ] || usage 1
    for id; do
        vga=$(qm config "$id" | sed -n 's/^vga: //p')
        case $vga in *virtio-gl*) fail "Machine $id has the display VirGL GPU, whose pictures cannot be shared. VirtIO-GPU works." ;; esac
        old=$(others "$id")
        if [ -n "$clipboard" ]; then
            vga=virtio,clipboard=vnc
            qm set "$id" --vga "$vga" > /dev/null
        fi
        ours=$display$wanted
        [[ $vga != *clipboard=vnc* ]] || ours+=$mouse
        qm set "$id" --args "${old:+$old }$ours" > /dev/null
        check "$id"
        good "Slipstream is on."
        [ "$(qm status "$id")" = "status: stopped" ] || echo "  ${yellow}${bold}Next:${plain} shut the machine down and start it again. Restarting from inside is not enough."
    done
    ;;
off)
    [ $# -gt 0 ] || usage 1
    for id; do
        old=$(others "$id")
        if [ -n "$old" ]; then qm set "$id" --args "$old" > /dev/null; else qm set "$id" --delete args > /dev/null; fi
        heading "$id"
        good "Slipstream is off, from the next start on."
    done
    ;;
check)
    [ "${1:-}" = --for-viewer ] && { for_viewer=1; shift; }
    [ $# -gt 0 ] || usage 1
    for id; do check "$id"; done
    ;;
tune)
    [ $# -gt 0 ] || usage 1
    for id; do tune "$id"; done
    ;;
status)
    printf "$bold%-8s %-10s %-25s %s$plain\n" VMID STATE NAME SLIPSTREAM
    qm list | awk 'NR > 1 { print $1, $3, $2 }' | while read -r id state name; do
        color=$dim
        if ! qm config "$id" | grep -q '^args: .*-display dbus,p2p=yes'; then ready="off"
        elif [ "$state" != running ]; then ready="on" color=$cyan
        elif tr '\0' ' ' < "/proc/$(cat "/run/qemu-server/$id.pid")/cmdline" | grep -q -- '-display dbus,p2p=yes'; then ready="on, ready" color=$green
        else ready="on after the next start" color=$yellow; fi
        tint=$dim
        [ "$state" != running ] || tint=$green
        printf "%-8s $tint%-10s$plain %-25s $color%s$plain\n" "$id" "$state" "$name" "$ready"
    done
    ;;
*) usage 1 ;;
esac

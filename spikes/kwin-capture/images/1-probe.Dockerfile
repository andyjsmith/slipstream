FROM fedora:latest
RUN dnf -y -q --setopt=install_weak_deps=False install kwin mesa-dri-drivers mesa-libEGL xorg-x11-server-Xwayland dbus-daemon wayland-utils pipewire wireplumber libcap procps-ng binutils
RUN setcap -r /usr/bin/kwin_wayland || true
RUN useradd -m u

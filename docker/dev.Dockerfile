# Build and test image for the Linux host: Fedora KDE, no GPU needed.
FROM fedora:44
RUN dnf -y -q install https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-44.noarch.rpm \
 && dnf -y -q --setopt=install_weak_deps=False install \
    rust cargo clippy rustfmt gcc clang-devel pkgconf-pkg-config \
    pipewire-devel x264-devel libxkbcommon-devel \
    kwin xdg-desktop-portal xdg-desktop-portal-kde mesa-dri-drivers mesa-libEGL libglvnd-gles \
    pipewire wireplumber pipewire-utils dbus-daemon dbus-tools xorg-x11-server-Xwayland \
    foot dejavu-sans-mono-fonts libcap procps-ng iproute iproute-tc ffmpeg-free \
 && (setcap -r /usr/bin/kwin_wayland || true) && useradd -m u

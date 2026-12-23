# Build and test image for the Linux host: Fedora KDE, no GPU needed.
FROM fedora:44
# Some mirrors nearly stand still. Slow ones are left, and what hangs all the same is started again.
RUN printf 'minrate=300k\ntimeout=10\nmax_parallel_downloads=10\n' >>/etc/dnf/dnf.conf \
 && printf '#!/bin/sh\nfor n in 1 2 3; do timeout 420 dnf -y -q --setopt=install_weak_deps=False install "$@" && exit; done; exit 1\n' >/usr/local/bin/get \
 && chmod +x /usr/local/bin/get
RUN get https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-44.noarch.rpm \
 && get \
    rust cargo clippy rustfmt gcc clang-devel pkgconf-pkg-config \
    pipewire-devel x264-devel libxkbcommon-devel \
    kwin xdg-desktop-portal xdg-desktop-portal-kde mesa-dri-drivers mesa-libEGL libglvnd-gles \
    pipewire wireplumber pipewire-utils dbus-daemon dbus-tools xorg-x11-server-Xwayland \
    foot dejavu-sans-mono-fonts libcap procps-ng iproute iproute-tc ffmpeg-free \
 && (setcap -r /usr/bin/kwin_wayland || true) && useradd -m u
# For the viewer, with an FFmpeg that has just what it needs: the one here lacks H.264 for legal reasons.
COPY ffmpeg.sh /tmp/
RUN get alsa-lib-devel libva-devel nasm make diffutils xz vulkan-loader mesa-vulkan-drivers \
    xorg-x11-server-Xvfb xdotool openbox && /tmp/ffmpeg.sh /opt/ffmpeg
ENV PKG_CONFIG_PATH=/opt/ffmpeg/lib/pkgconfig SLIP_STATIC_FFMPEG=1

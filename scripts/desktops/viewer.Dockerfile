# The viewer on an X11 screen, with programs that act as its user.
FROM fedora:44
RUN dnf -y -q --setopt=install_weak_deps=False install xorg-x11-server-Xvfb openbox xdotool xclip ImageMagick python3-gobject gobject-introspection gtk4 \
    alsa-lib libva libxkbcommon-x11 mesa-vulkan-drivers mesa-dri-drivers mesa-libEGL vulkan-loader procps-ng dejavu-sans-fonts dbus-libs

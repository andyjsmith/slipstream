FROM slip-kwin-probe
USER root
RUN dnf -y -q --setopt=install_weak_deps=False install xdg-desktop-portal-kde xdg-desktop-portal python3-gobject python3-dbus gstreamer1 gstreamer1-plugins-base pipewire-gstreamer foot weston-demo dejavu-sans-mono-fonts qt6-qttools || dnf -y -q --setopt=install_weak_deps=False --skip-unavailable install xdg-desktop-portal-kde xdg-desktop-portal python3-gobject python3-dbus gstreamer1 gstreamer1-plugins-base pipewire-gstreamer foot weston weston-demo dejavu-sans-mono-fonts

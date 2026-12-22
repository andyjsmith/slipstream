FROM slip-kwin-bench
USER root
RUN dnf -y -q --setopt=install_weak_deps=False install gcc pipewire-devel wayland-devel wayland-protocols-devel pkgconf-pkg-config

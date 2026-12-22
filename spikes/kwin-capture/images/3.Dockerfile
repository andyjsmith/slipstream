FROM slip-kwin-bench
USER root
RUN dnf -y -q --setopt=install_weak_deps=False install pipewire-utils dbus-tools jq

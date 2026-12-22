# Full Plasma desktop to try the host with.
FROM slip-dev
RUN dnf -y -q --setopt=install_weak_deps=False install \
    plasma-workspace plasma-desktop konsole dolphin kwrite breeze-icon-theme google-noto-sans-vf-fonts firefox sudo \
 && echo "u ALL=(ALL) NOPASSWD: ALL" > /etc/sudoers.d/u && chmod 440 /etc/sudoers.d/u
# See no-udmabuf.c. It stays idle where /dev/udmabuf exists. Preloading does not work on programs with file
# capabilities, so those go; a container does not grant them anyway.
COPY no-udmabuf.c /tmp/
RUN dnf -y -q install libdrm-devel \
 && gcc -O2 -Wall -Werror -shared -fPIC $(pkg-config --cflags libdrm) -o /usr/local/lib/no-udmabuf.so /tmp/no-udmabuf.c \
 && { [ -z "$(getcap /usr/bin/kwin_wayland)" ] || setcap -r /usr/bin/kwin_wayland; } \
 && printf '#!/bin/sh\nLD_PRELOAD=/usr/local/lib/no-udmabuf.so exec /usr/bin/kwin_wayland "$@"\n' > /usr/local/bin/kwin_wayland \
 && chmod 755 /usr/local/bin/kwin_wayland

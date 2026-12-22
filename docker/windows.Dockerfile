# Builds the Windows host from Linux: MinGW and a static x264 of the version Fedora ships.
FROM slip-dev
RUN dnf -y -q install rust-std-static-x86_64-pc-windows-gnu mingw64-gcc mingw64-winpthreads-static nasm git-core make diffutils
RUN git clone -q https://code.videolan.org/videolan/x264.git /tmp/x264 && cd /tmp/x264 && git checkout -q b35605ac \
 && ./configure --host=x86_64-w64-mingw32 --cross-prefix=x86_64-w64-mingw32- --prefix=/opt/x264-win \
    --enable-static --disable-cli --disable-opencl --disable-interlaced --bit-depth=8 >/dev/null \
 && make -j8 install >/dev/null && rm -rf /tmp/x264

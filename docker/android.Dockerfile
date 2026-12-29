# Builds the Android app: the SDK, the NDK, and Rust for the processors of phones, tablets, and the emulator.
# Building this image accepts the licenses of the Android SDK.
FROM debian:13
RUN apt-get -qq update && apt-get -y -qq --no-install-recommends install \
    ca-certificates curl unzip xz-utils git make gcc libc6-dev nasm pkg-config openjdk-21-jdk-headless >/dev/null \
 && rm -rf /var/lib/apt/lists/*
ENV ANDROID_HOME=/opt/android JAVA_HOME=/usr/lib/jvm/java-21-openjdk-amd64 NDK=28.2.13676358 GRADLE=8.14.3 \
    RUSTUP_HOME=/opt/rustup PATH=/opt/cargo/bin:/opt/gradle/bin:/opt/android/platform-tools:/opt/android/cmdline-tools/latest/bin:/usr/bin:/bin:/usr/sbin:/sbin
RUN mkdir -p $ANDROID_HOME/cmdline-tools && cd /tmp \
 && curl -fsSLo t.zip https://dl.google.com/android/repository/commandlinetools-linux-13114758_latest.zip \
 && unzip -q t.zip -d $ANDROID_HOME/cmdline-tools && mv $ANDROID_HOME/cmdline-tools/cmdline-tools $ANDROID_HOME/cmdline-tools/latest \
 && curl -fsSLo g.zip https://services.gradle.org/distributions/gradle-$GRADLE-bin.zip && unzip -q g.zip -d /opt && mv /opt/gradle-$GRADLE /opt/gradle && rm t.zip g.zip \
 && (yes | sdkmanager --licenses >/dev/null) \
 && sdkmanager "platform-tools" "platforms;android-36" "build-tools;36.0.0" "ndk;$NDK" >/dev/null
RUN curl -fsSL https://sh.rustup.rs | CARGO_HOME=/opt/cargo sh -s -- -y -q --profile minimal -c clippy -t aarch64-linux-android,x86_64-linux-android

# Called from Rust.
-keep class io.github.andyjsmith.slipstream.Core { *; }
-keep interface io.github.andyjsmith.slipstream.Core$Listener { *; }
-keepclassmembers class * implements io.github.andyjsmith.slipstream.Core$Listener { void onNews(...); }

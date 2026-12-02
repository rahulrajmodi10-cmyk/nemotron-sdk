# Keep JNI entry points if minification is enabled in the future.
-keepclasseswithmembernames class * {
    native <methods>;
}

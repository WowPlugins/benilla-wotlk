// The Gradle side of the Android build. It packages; cargo builds.
//
// The APK needs one thing cargo cannot produce: an `Activity` subclass, because Android only
// delivers a gamepad's key and axis events to Java (`dispatchKeyEvent`,
// `dispatchGenericMotionEvent`) and only a `GameActivity` subclass ever sees them — a
// `NativeActivity` attaches its own native input queue and Java is bypassed entirely. That class
// is `app/src/main/java/com/benilla/wotlk/MainActivity.java`; the Rust half is
// `crates/benilla-android` (the cdylib) and `crates/benilla-app/src/android_pad.rs` (the JNI
// exports it calls). `docs/android-port.md` has the whole picture.
//
// Plugins and dependencies resolve from the Aliyun mirrors first: Google's own Maven host is not
// reachable from mainland networks, which is where this port is built.
pluginManagement {
    repositories {
        maven("https://maven.aliyun.com/repository/google")
        maven("https://maven.aliyun.com/repository/maven-public")
        maven("https://maven.aliyun.com/repository/gradle-plugin")
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        maven("https://maven.aliyun.com/repository/google")
        maven("https://maven.aliyun.com/repository/maven-public")
        google()
        mavenCentral()
    }
}

rootProject.name = "benilla"
include(":app")

plugins {
    id("com.android.application")
}

// Where cargo puts this app's cdylib. One target: the phone build ships aarch64 only, as the
// cargo-apk metadata it replaces did (armv7 goes back in once aarch64 alone is confirmed on a
// device). `docs/android-port.md` names the cargo command that fills it.
//
// `-PbenillaProfile=debug` packages the dev-profile cdylib instead — an iteration loop on a device
// wants the faster build, while the shipped APK is the release one.
val cargoProfile = providers.gradleProperty("benillaProfile").getOrElse("release")
val cargoRelease = rootProject.file("../target/aarch64-linux-android/$cargoProfile")
val cargoLib = File(cargoRelease, "libbenilla_android.so")

android {
    namespace = "com.benilla.wotlk"
    compileSdk = 37

    defaultConfig {
        applicationId = "com.benilla.wotlk"
        // cpal's Android backend links `-laaudio` unconditionally and AAudio joined the NDK
        // sysroot at API 26, so 26 is the floor, not a preference (the same floor the
        // cargo-apk metadata documented).
        minSdk = 26
        // Kept at what the verified device build declared; the permission model is the one that
        // build was tested under (`MANAGE_EXTERNAL_STORAGE` granted by hand, `Android/media` for
        // state). Raising it is a separate change with its own device test.
        targetSdk = 34
        versionCode = 1
        // Matches `[workspace.package] version` in the root Cargo.toml.
        versionName = "0.1.0"

        ndk {
            abiFilters += "arm64-v8a"
        }
    }

    buildTypes {
        release {
            // No R8: the release APK is a sideload build, and the class names the native side
            // binds by JNI (`com.benilla.wotlk.MainActivity`) must survive whatever the shrinker
            // thinks of them.
            isMinifyEnabled = false
        }
    }

    // The Rust half is not built here: cargo owns its own incremental compilation, and a Gradle
    // task that shelled out to it would rebuild the world on every `assemble`. The `syncCargoLib`
    // task below copies the one file the APK needs into the standard source set instead — pointing
    // jniLibs straight at cargo's output directory does not work, because the packager hashes every
    // file in a source directory and cargo's tree holds its own lock files (a concurrent `cargo
    // build` fails the merge with "Accessing unreadable inputs").
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

// Copies cargo's cdylib into the app's jniLibs, and fails loudly when it is not there: a missing
// `.so` would otherwise produce an APK that installs and dies at `System.loadLibrary` with nothing
// to read.
val syncCargoLib by tasks.registering {
    group = "benilla"
    description = "Copies the cargo-built libbenilla_android.so into app/src/main/jniLibs."
    doLast {
        if (!cargoLib.isFile) {
            val release = if (cargoProfile == "release") " --release" else ""
            throw GradleException(
                "missing ${cargoLib.path}: build the cdylib first, from the repository root:\n" +
                    "  cargo build -p benilla-android$release --target aarch64-linux-android\n" +
                    "(ANDROID_NDK_HOME, CC_aarch64_linux_android, CXX_aarch64_linux_android and " +
                    "AR_aarch64_linux_android must name the NDK, see docs/android-port.md)"
            )
        }
        val dest = layout.projectDirectory.dir("src/main/jniLibs/arm64-v8a").asFile
        dest.mkdirs()
        cargoLib.copyTo(File(dest, "libbenilla_android.so"), overwrite = true)
    }
}

tasks.named("preBuild") {
    dependsOn(syncCargoLib)
}

dependencies {
    // GameActivity: the Activity base class `MainActivity` extends. android-activity 0.6.1 is
    // built against the 4.4.0 line, and a 5.x would be a different native JNI contract.
    implementation("androidx.games:games-activity:4.4.0")
    // GameActivity extends AppCompatActivity, so the activity's theme must descend from an
    // AppCompat one (a plain `@android:style` theme throws at start).
    implementation("androidx.appcompat:appcompat:1.6.1")
}

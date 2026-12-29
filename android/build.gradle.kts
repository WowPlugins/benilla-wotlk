// AGP 9 carries its own Kotlin/Java support, so no separate kotlin-android plugin is declared.
// The pair here and in gradle/wrapper/gradle-wrapper.properties is the one this machine's toolchain
// builds: JDK 25 needs Gradle 9.x, and AGP 9.3.1 is the version that matches it.
plugins {
    id("com.android.application") version "9.3.1" apply false
}

// Versions are pinned so a fresh clone builds the same app as CI.
// AGP 9 has built-in Kotlin support (KGP 2.2.10), so the kotlin-android
// plugin must NOT be applied; only the Compose compiler plugin is added.
plugins {
    id("com.android.application") version "9.1.0" apply false
    id("org.jetbrains.kotlin.plugin.compose") version "2.2.10" apply false
    id("org.jlleitschuh.gradle.ktlint") version "12.1.2" apply false
    id("io.gitlab.arturbosch.detekt") version "1.23.8" apply false
}

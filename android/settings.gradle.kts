pluginManagement {
    repositories {
        google()
        // Maven Central's CDN sometimes answers GitHub-hosted runners with
        // 403/429, which Gradle reports as "plugin ... was not found" even
        // though the artifact exists. Google publishes a full mirror of Maven
        // Central; try it first and keep mavenCentral() for anything it lags
        // behind.
        maven("https://maven-central.storage-download.googleapis.com/maven2/")
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        maven("https://maven-central.storage-download.googleapis.com/maven2/")
        mavenCentral()
    }
}

rootProject.name = "LibreTab"
include(":app")

pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode = RepositoriesMode.FAIL_ON_PROJECT_REPOS
    repositories {
        google()
        mavenCentral()
        // Termux only publishes its libraries on JitPack. Nothing else may come from there, and the
        // artifacts are pinned by checksum in gradle/verification-metadata.xml.
        exclusiveContent {
            forRepository { maven("https://jitpack.io") }
            filter { includeGroup("com.termux.termux-app") }
        }
    }
}

rootProject.name = "rsnake"
include(":app")

import javax.inject.Inject
import org.gradle.process.ExecOperations

plugins {
    id("com.android.application")
}

val repoRoot = rootDir.resolve("..")

// Cargo.toml is the single source of truth for the version, as for the Windows installer.
val crateVersion = providers.fileContents(layout.projectDirectory.file("../../Cargo.toml")).asText.get()
    .let { Regex("""(?m)^version\s*=\s*"((\d+)\.(\d+)\.(\d+)[^"]*)"""").find(it) }
    ?: error("Unable to read the version from Cargo.toml")

// Google Play refuses a versionCode it has already seen, even in a draft: 0.4.5 gives 40500, and
// -PbuildNumber=1..99 allows uploading the same rsnake version again.
val crateVersionCode = crateVersion.groupValues.drop(2).map(String::toInt).let { (major, minor, patch) ->
    val build = providers.gradleProperty("buildNumber").getOrElse("0").toInt()
    require(minor < 100 && patch < 100 && build in 0..99) { "versionCode overflow: ${crateVersion.value}, build $build" }
    major * 1_000_000 + minor * 10_000 + patch * 100 + build
}

// Upload key, see android/README.md. Without it, release builds stay unsigned.
val keystorePath = providers.environmentVariable("RSNAKE_KEYSTORE").orNull

// Android ABI to Rust target
val rustTargets = mapOf(
    "arm64-v8a" to "aarch64-linux-android",
    "armeabi-v7a" to "armv7-linux-androideabi",
    "x86_64" to "x86_64-linux-android",
)

android {
    namespace = "io.github.fromtherags.rsnake"
    compileSdk = 36
    // r28+ aligns native code on 16 KB pages by default, which Google Play requires
    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = "io.github.fromtherags.rsnake"
        minSdk = 26
        targetSdk = 36
        versionCode = crateVersionCode
        versionName = crateVersion.groupValues[1]
        ndk { abiFilters += rustTargets.keys }
    }

    signingConfigs {
        if (keystorePath != null) {
            create("upload") {
                storeFile = file(keystorePath)
                storePassword = System.getenv("RSNAKE_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("RSNAKE_KEY_ALIAS") ?: "upload"
                keyPassword = System.getenv("RSNAKE_KEY_PASSWORD") ?: System.getenv("RSNAKE_KEYSTORE_PASSWORD")
            }
        }
    }

    buildTypes {
        release { signingConfig = signingConfigs.findByName("upload") }
    }

    // Ready-to-load presets, as in the Windows installer
    sourceSets["main"].assets.directories.add(repoRoot.resolve("Best_configurations").path)

    externalNativeBuild {
        ndkBuild { path = file("src/main/jni/Android.mk") }
    }

    packaging {
        jniLibs {
            // rsnake is a program, not a library: it must be extracted on disk to be executed. Since
            // Android 10, the native library directory is the only place an app may execute from.
            useLegacyPackaging = true
            // The libtermux.so of the Termux AAR is aligned on 4 KB. Ours (src/main/jni) comes first.
            pickFirsts += "**/libtermux.so"
        }
    }

    lint {
        warningsAsErrors = true
        // Dependency updates are handled by Dependabot
        disable += listOf("GradleDependency", "AndroidGradlePluginVersion", "NewerVersionAvailable", "OldTargetApi")
        // Looks at the Termux AAR, not at what is packaged: see check_page_size.py
        disable += "Aligned16KB"
        // x86_64 is there, but lint does not evaluate rustTargets
        disable += "ChromeOsAbiSupport"
    }
}

dependencies {
    implementation("com.termux.termux-app:terminal-view:v0.119.0-beta.3")
    implementation("androidx.core:core:1.17.0")
}

/** Builds the rsnake executable for each ABI, named as a library so that Android installs it. */
abstract class CargoBuild @Inject constructor(
    private val exec: ExecOperations,
    private val files: FileSystemOperations,
) : DefaultTask() {
    @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val sources: ConfigurableFileCollection

    @get:Internal abstract val repository: DirectoryProperty
    @get:Internal abstract val ndkDirectory: DirectoryProperty
    @get:Input abstract val ndkVersion: Property<String>
    @get:Input abstract val targets: MapProperty<String, String>
    @get:Input abstract val minSdk: Property<Int>
    @get:OutputDirectory abstract val outputDirectory: DirectoryProperty

    @TaskAction
    fun build() {
        exec.exec {
            workingDir(repository)
            environment("ANDROID_NDK_HOME", ndkDirectory.get().asFile.path)
            commandLine("cargo", "ndk", "--platform", minSdk.get())
            targets.get().keys.forEach { args("--target", it) }
            args("build", "--release", "--locked", "--bin", "rsnake")
        }
        files.sync {
            into(outputDirectory)
            targets.get().forEach { (abi, target) ->
                from(repository.file("target/$target/release/rsnake")) {
                    into(abi)
                    rename { "librsnake.so" }
                }
            }
        }
    }
}

val cargoBuild = tasks.register<CargoBuild>("cargoBuild") {
    group = "build"
    description = "Cross-compiles rsnake for Android with cargo-ndk"
    repository = repoRoot
    sources.from(
        repoRoot.resolve("src"), repoRoot.resolve("build.rs"), repoRoot.resolve("Cargo.toml"),
        repoRoot.resolve("Cargo.lock"), repoRoot.resolve("rust-toolchain.toml"), repoRoot.resolve(".cargo"),
    )
    ndkDirectory = androidComponents.sdkComponents.ndkDirectory
    ndkVersion = android.ndkVersion
    targets = rustTargets
    minSdk = android.defaultConfig.minSdk
}

androidComponents.onVariants { variant ->
    variant.sources.jniLibs?.addGeneratedSourceDirectory(cargoBuild, CargoBuild::outputDirectory)
}

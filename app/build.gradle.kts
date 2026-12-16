plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.emux86.app"
    compileSdk = 36

    defaultConfig {
        applicationId = "com.emux86.app"
        minSdk = 30
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        ndk { abiFilters += "arm64-v8a" }
    }

    signingConfigs {
        // Set these four in the environment to get an installable release build.
        System.getenv("EMUX_KEYSTORE")?.takeIf { it.isNotEmpty() }?.let { path ->
            create("release") {
                storeFile = file(path)
                storePassword = System.getenv("EMUX_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("EMUX_KEY_ALIAS")
                keyPassword = System.getenv("EMUX_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release")
        }
    }

    // The engine is a program, so it must exist as a real file after install.
    packaging { jniLibs { useLegacyPackaging = true } }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

kotlin { jvmToolchain(17) }

// Fail early instead of shipping an app that can't start a VM.
val checkEngine by tasks.registering {
    val needed = listOf("libemux_core.so", "libqemu.so").map { file("src/main/jniLibs/arm64-v8a/$it") } +
        file("src/main/assets/firmware/bios-256k.bin")
    doLast {
        val missing = needed.filterNot { it.exists() }
        check(missing.isEmpty()) { "Missing ${missing.joinToString { it.name }}. See 'Build the APK' in README.md." }
    }
}
tasks.named("preBuild") { dependsOn(checkEngine) }

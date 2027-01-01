plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "dev.freeborn.mesh.vpn"
    compileSdk = 35

    defaultConfig {
        minSdk = 26
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        consumerProguardFiles("consumer-rules.pro")
    }

    flavorDimensions += "distribution"
    productFlavors {
        create("stock") {
            dimension = "distribution"
            // Store-safe build: zero elevated-privilege hooks or daemon probes.
            buildConfigField("boolean", "ENABLE_LOCAL_DAEMON_PROBE", "false")
        }
        create("root") {
            dimension = "distribution"
            // Opt-in local daemon flavor paired with packaging/android-root-zip.
            buildConfigField("boolean", "ENABLE_LOCAL_DAEMON_PROBE", "true")
        }
    }

    buildFeatures {
        buildConfig = true
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.appcompat:appcompat:1.7.0")
    implementation(project(":tauri-android"))
}

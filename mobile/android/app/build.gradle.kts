plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "org.rcad.mobile"
    compileSdk = 35

    defaultConfig {
        applicationId = "org.rcad.mobile"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "1.0"
    }

    // The same fixed, non-secret sideload key as rCAD Capture, so every build (CI or local)
    // installs over the previous one. It protects nothing.
    signingConfigs {
        create("sideload") {
            storeFile = file("sideload.keystore")
            storePassword = "rcadcapture"
            keyAlias = "rcadcapture"
            keyPassword = "rcadcapture"
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("sideload")
        }
        debug {
            signingConfig = signingConfigs.getByName("sideload")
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
    implementation("androidx.activity:activity-ktx:1.9.3")
    implementation("androidx.core:core-ktx:1.16.0")
    implementation("androidx.coordinatorlayout:coordinatorlayout:1.2.0")
    implementation("com.google.android.material:material:1.12.0")
    testImplementation("junit:junit:4.13.2")
    // the real org.json for the JVM unit tests (Android's is a stub there)
    testImplementation("org.json:json:20240303")
}

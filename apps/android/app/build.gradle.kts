plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

val number = (findProperty("version") as String?)?.takeIf { it.first().isDigit() } ?: "0.0.0"

android {
    namespace = "io.github.andyjsmith.slipstream"
    compileSdk = 36
    buildToolsVersion = "36.0.0"
    ndkVersion = System.getenv("NDK") ?: "28.2.13676358"
    defaultConfig {
        applicationId = "io.github.andyjsmith.slipstream"
        minSdk = 29
        targetSdk = 36
        // The Rust part is built for these.
        ndk { abiFilters += setOf("arm64-v8a", "x86_64") }
        versionName = number
        versionCode = number.split('.').map { it.toInt() }.let { (a, b, c) -> a * 10000 + b * 100 + c }.coerceAtLeast(1)
    }
    signingConfigs {
        create("given") {
            System.getenv("KEY_FILE")?.let {
                storeFile = file(it)
                storePassword = System.getenv("KEY_PASSWORD")
                keyAlias = System.getenv("KEY_ALIAS")
                keyPassword = System.getenv("KEY_PASSWORD")
            }
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard.pro")
            if (System.getenv("KEY_FILE") != null) signingConfig = signingConfigs["given"]
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    buildFeatures { compose = true }
    lint {
        abortOnError = true
        // The versions here are raised by hand, and the app has only one language.
        disable += setOf("GradleDependency", "AndroidGradlePluginVersion", "NewerVersionAvailable", "OldTargetApi")
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.09.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.activity:activity-compose:1.11.0")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.9.4")
    implementation("androidx.core:core-ktx:1.17.0")
    testImplementation("junit:junit:4.13.2")
}

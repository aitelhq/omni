plugins {
    id("com.android.application") version "8.13.1"
    id("org.jetbrains.kotlin.android") version "2.2.20"
}

android {
    buildFeatures { buildConfig = true }
    namespace = "io.aitelecom.omni"
    compileSdk = 36
    defaultConfig {
        applicationId = "io.aitelecom.omni.capture"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.2.0-dev"
    }
    sourceSets["main"].apply {
        java.srcDir("../../target/mobile/uniffi")
        jniLibs.srcDir("../../target/mobile/jniLibs")
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation("net.java.dev.jna:jna:5.17.0@aar")
}

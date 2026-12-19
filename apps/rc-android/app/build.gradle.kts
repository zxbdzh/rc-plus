import java.io.FileInputStream
import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

val signingProps = Properties().apply {
    val homeCfg = file("${System.getProperty("user.home")}/.config/rc-plus/android-signing.properties")
    if (homeCfg.isFile) {
        FileInputStream(homeCfg).use { load(it) }
    }
}

fun signingValue(envKey: String, propKey: String): String? =
    System.getenv(envKey)?.takeIf { it.isNotBlank() }
        ?: signingProps.getProperty(propKey)?.takeIf { it.isNotBlank() }

val releaseStorePath = signingValue("RC_ANDROID_KEYSTORE_PATH", "storeFile")
val releaseStorePass = signingValue("RC_ANDROID_KEYSTORE_PASSWORD", "storePassword")
val releaseKeyAlias = signingValue("RC_ANDROID_KEY_ALIAS", "keyAlias")
val releaseKeyPass = signingValue("RC_ANDROID_KEY_PASSWORD", "keyPassword")
val hasReleaseSigning = !releaseStorePath.isNullOrBlank() &&
    !releaseStorePass.isNullOrBlank() &&
    !releaseKeyAlias.isNullOrBlank() &&
    !releaseKeyPass.isNullOrBlank() &&
    file(releaseStorePath).isFile

val appVersionName = System.getenv("RC_BUILD_VERSION")
    ?.trim()
    ?.removePrefix("v")
    ?.takeIf { it.isNotEmpty() }
    ?: "0.1.0"

// 数字尾号是自用修订版，不是预发布；保持与发布清单的编码一致，越界直接拒绝。
val parts = Regex("""(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([1-9]\d*))?""")
    .matchEntire(appVersionName)?.groupValues ?: error("Invalid RC Plus version: $appVersionName")
val (major, minor, patch, revision) = parts.drop(1).map { it.ifEmpty { "0" }.toInt() }
require(major in 0..20 && minor in 0..99 && patch in 0..999 && revision in 0..999)
val appVersionCode = (((major * 100 + minor) * 1000 + patch) * 1000 + revision).coerceAtLeast(1)

val releaseBase = "https://github.com/zxbdzh/rc-plus/releases"
val updateManifestUrls = listOf("https://ghfast.top/", "https://gh-proxy.com/", "")
    .joinToString(",") { "$it$releaseBase/latest/download/latest.json" }

android {
    namespace = "com.rc.android"
    compileSdk = 35

    base {
        archivesName.set("remote-control")
    }

    defaultConfig {
        applicationId = "com.rc.android.plus"
        minSdk = 29
        targetSdk = 35
        versionCode = appVersionCode
        versionName = appVersionName
        buildConfigField("String", "UPDATE_MANIFEST_URLS", "\"$updateManifestUrls\"")

        ndk {
            abiFilters += listOf("arm64-v8a")
        }
        resourceConfigurations += listOf("zh", "en")
    }

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(releaseStorePath!!)
                storePassword = releaseStorePass
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPass
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
        }
        debug {
            applicationIdSuffix = ".debug"
            versionNameSuffix = "-debug"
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

    buildFeatures {
        compose = true
        buildConfig = true
    }

    packaging {
        jniLibs {
            useLegacyPackaging = true
            excludes += listOf("**/libiroh.so", "**/libiroh_relay.so")
        }
        dex {
            // Keep Debug uncompressed for fastest local build/install; Release overrides to true below for smallest APK.
            useLegacyPackaging = false
        }
        resources {
            excludes += listOf("/META-INF/{AL2.0,LGPL2.1}", "DebugProbesKt.bin", "META-INF/*.version")
        }
    }
}

androidComponents {
    onVariants(selector().withBuildType("release")) { variant ->
        variant.packaging.dex.useLegacyPackaging.set(true)
    }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2025.02.00")
    implementation(composeBom)

    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.8.7")
    implementation("androidx.activity:activity-compose:1.10.0")
    // MainActivity 需要 Activity Result 回调，不能沿用 biometric 传入的 Fragment 1.2.5。
    implementation("androidx.fragment:fragment:1.7.1")
    implementation("androidx.biometric:biometric:1.1.0")
    implementation("androidx.security:security-crypto:1.1.0")

    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-graphics")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material:material-icons-extended")

    // Offline QR code scanner (CameraX + lightweight C++ zxing-cpp, zero GMS required)
    val cameraXVersion = "1.4.1"
    implementation("androidx.camera:camera-core:$cameraXVersion")
    implementation("androidx.camera:camera-camera2:$cameraXVersion")
    implementation("androidx.camera:camera-lifecycle:$cameraXVersion")
    implementation("androidx.camera:camera-view:$cameraXVersion")
    implementation("io.github.zxing-cpp:android:2.3.0")

    testImplementation("junit:junit:4.13.2")
}

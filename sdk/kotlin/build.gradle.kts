plugins {
    kotlin("jvm") version "2.2.20"
    `java-library`
}

group = "io.github.anomal3"
version = "0.1.0"
description = "UFS (Unattended File Sync) for Kotlin: coroutines and Flow over the Java SDK"

kotlin { jvmToolchain(21) }

repositories { mavenCentral() }

dependencies {
    api("io.github.anomal3:ufs:0.1.0")
    api("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.9.0")
    testImplementation(kotlin("test"))
}

tasks.test {
    useJUnitPlatform()
    environment("UFS_LIB", System.getenv("UFS_LIB") ?: "")
    testLogging { events("passed", "failed"); exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL }
}

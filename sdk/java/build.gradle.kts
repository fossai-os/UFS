plugins {
    `java-library`
}

group = "io.github.anomal3"
version = "0.1.0"
description = "UFS (Unattended File Sync) for Java: encrypted folder synchronization through GitHub, GitLab, WebDAV, Yandex Disk, Google Drive, SVN"

java {
    toolchain { languageVersion = JavaLanguageVersion.of(21) }
    withSourcesJar()
}

repositories { mavenCentral() }

dependencies {
    api("net.java.dev.jna:jna:5.15.0")
    api("com.google.code.gson:gson:2.11.0")
    testImplementation("org.junit.jupiter:junit-jupiter:5.11.3")
    testRuntimeOnly("org.junit.platform:junit-platform-launcher")
}

tasks.test {
    useJUnitPlatform()
    environment("UFS_LIB", System.getenv("UFS_LIB") ?: "")
    testLogging { events("passed", "failed"); exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL }
}

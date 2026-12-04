import org.jmailen.gradle.kotlinter.tasks.FormatTask
import org.jmailen.gradle.kotlinter.tasks.LintTask

plugins {
    alias(libs.plugins.kotlinter)
}

kotlinter {
    ktlintVersion = libs.versions.ktlint.get()
}

val kotlinFormattingSources =
    fileTree(rootDir) {
        include("*.gradle.kts")
        include("buildSrc/*.gradle.kts")
        include("server-rs/*.gradle.kts")
        include("buildSrc/src/**/*.kt")
        exclude("**/build/**")
    }

tasks.register<LintTask>("lintKotlin") {
    group = "verification"
    source(kotlinFormattingSources)
    reports.set(mapOf("plain" to layout.buildDirectory.file("reports/kotlinter/lint.txt").get().asFile))
}

tasks.register<FormatTask>("formatKotlin") {
    group = "verification"
    source(kotlinFormattingSources)
    report.set(layout.buildDirectory.file("reports/kotlinter/format.txt"))
}

tasks.register("build") {
    group = "build"
    dependsOn("lintKotlin", ":frontend:build", ":server-rs:cargoCheck")
}

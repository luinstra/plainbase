import groovy.json.JsonSlurper
import org.gradle.api.file.DirectoryProperty
import org.gradle.api.file.RegularFileProperty
import org.gradle.api.provider.Property
import org.gradle.process.ExecOperations
import org.gradle.work.DisableCachingByDefault
import java.io.ByteArrayOutputStream
import java.io.File
import javax.inject.Inject

@DisableCachingByDefault(because = "Checks the installed Rust toolchain every time.")
abstract class VerifyRustToolchain : DefaultTask() {
    @get:InputFile
    abstract val toolchainFile: RegularFileProperty

    @get:Input
    abstract val rustcExecutable: Property<String>

    @get:Inject
    protected abstract val execOperations: ExecOperations

    @TaskAction
    fun verify() {
        val pinFile = toolchainFile.get().asFile
        val channelPattern = Regex("""(?m)^\s*channel\s*=\s*"([^"]+)"\s*(?:#.*)?$""")
        val channel = channelPattern.find(pinFile.readText())?.groupValues?.get(1)
            ?: throw GradleException("Cannot read the Rust toolchain channel from ${pinFile.name}")
        val rustc = version(rustcExecutable.get(), pinFile.parentFile)
        val cargo = version("cargo", pinFile.parentFile)
        if (rustc.first != channel || cargo.first != channel) {
            throw GradleException(
                "Expected rustc and cargo $channel from ${pinFile.name}. " +
                    "Found rustc --version: ${rustc.second} and cargo --version: ${cargo.second}.",
            )
        }
    }

    private fun version(tool: String, workspace: File): Pair<String?, String> {
        val stdout = ByteArrayOutputStream()
        val stderr = ByteArrayOutputStream()
        val exit = try {
            execOperations.exec {
                workingDir(workspace)
                commandLine(tool, "--version")
                standardOutput = stdout
                errorOutput = stderr
                isIgnoreExitValue = true
            }.exitValue
        } catch (failure: GradleException) {
            return null to (failure.message ?: "could not start $tool")
        }
        val report = stdout.toString(Charsets.UTF_8).trim()
        if (exit != 0) {
            return null to "exit $exit (${stderr.toString(Charsets.UTF_8).trim()})"
        }
        return report.split(Regex("\\s+")).getOrNull(1) to report
    }
}

abstract class RustCargoTask : DefaultTask() {
    @get:Internal
    abstract val workspaceDirectory: DirectoryProperty

    @get:InputDirectory
    abstract val frontendDist: DirectoryProperty

    @get:Input
    abstract val offline: Property<Boolean>

    @get:Input
    abstract val rustcExecutable: Property<String>

    @get:Input
    @get:Optional
    abstract val releaseVersion: Property<String>

    @get:Inject
    protected abstract val execOperations: ExecOperations

    protected fun cargo(vararg args: String, output: ByteArrayOutputStream? = null) {
        val flags =
            when {
                args.first() == "fmt" -> emptyList()
                offline.get() -> listOf("--locked", "--offline")
                else -> listOf("--locked")
            }
        val command = listOf("cargo", args.first()) + flags + args.drop(1)
        val result = execOperations.exec {
            workingDir(workspaceDirectory.get().asFile)
            environment("CFLAGS", "-ffp-contract=off")
            environment("PLAINBASE_FRONTEND_DIST", frontendDist.get().asFile.absolutePath)
            environment("RUSTC", rustcExecutable.get())
            releaseVersion.orNull?.let { environment("PLAINBASE_RELEASE_VERSION", it) }
            commandLine(command)
            if (output != null) {
                standardOutput = output
            }
            isIgnoreExitValue = true
        }
        if (result.exitValue != 0) {
            throw GradleException("${command.joinToString(" ")} failed with exit ${result.exitValue}")
        }
    }
}

@DisableCachingByDefault(because = "Cargo checks formatting and lints the workspace.")
abstract class LintRustWorkspace : RustCargoTask() {
    @TaskAction
    fun verify() {
        cargo("fmt", "--all", "--check")
        cargo("clippy", "--workspace", "--all-targets", "--", "-D", "warnings")
    }
}

@DisableCachingByDefault(because = "Cargo runs the workspace tests.")
abstract class TestRustWorkspace : RustCargoTask() {
    @TaskAction
    fun verify() {
        cargo("test", "--workspace")
    }
}

@DisableCachingByDefault(because = "Cargo tracks Rust and cross-project build inputs.")
abstract class BuildRustRelease : RustCargoTask() {
    @get:Internal
    abstract val targetDirectory: DirectoryProperty

    @get:Input
    @get:Optional
    abstract val targetTriple: Property<String>

    @get:OutputFile
    abstract val executable: RegularFileProperty

    @TaskAction
    fun build() {
        val targetArgs = targetTriple.orNull?.let { listOf("--target", it) }.orEmpty()
        val output = ByteArrayOutputStream()
        cargo(
            "build",
            "--release",
            "-p",
            "plainbase-cli",
            "--target-dir",
            targetDirectory.get().asFile.absolutePath,
            "--message-format=json-render-diagnostics",
            *targetArgs.toTypedArray(),
            output = output,
        )
        val binary = executable.get().asFile
        // Cargo may pick a different target from user config while an older binary still exists here.
        val json = JsonSlurper()
        val built = output.toString(Charsets.UTF_8).lineSequence()
            .filter { it.startsWith("{") }
            .mapNotNull { (json.parseText(it) as? Map<*, *>)?.get("executable") as? String }
            .map { File(it).canonicalFile }
            .toList()
        if (built.singleOrNull() != binary.canonicalFile || !binary.isFile) {
            throw GradleException("Expected Cargo to build $binary, but it reported $built. Check -PcargoTarget and Cargo build.target.")
        }
    }
}

@DisableCachingByDefault(because = "Runs tests and starts the release executable.")
abstract class VerifyProductionDist : RustCargoTask() {
    @get:InputFile
    abstract val executable: RegularFileProperty

    @get:InputFile
    abstract val smokeScript: RegularFileProperty

    @TaskAction
    fun verify() {
        val tests = mapOf(
            "frontend_bundle" to listOf(
                "every_top_level_bundle_entry_that_could_name_a_root_is_a_reserved_segment",
                "the_bundles_assets_is_flat_every_entry_is_a_dotted_regular_file_so_none_can_name_a_root",
                "the_app_stylesheets_carry_no_palette_declarations",
                "h2_the_frontend_bundle_ledger_and_the_served_tree_name_exactly_the_same_top_level_entries",
                "_plainbase_holds_exactly_the_two_non_empty_regular_fallback_resources",
                "every_frontend_bundle_directories_entry_is_flat_its_route_matches_exactly_one_path_segment",
            ),
            "shell_script_hash_native" to listOf("embedded_bootstrap_hash_matches_body_bytes"),
            "shell_security_headers" to listOf(
                "the_inline_bootstrap_ends_before_the_first_stylesheet_in_the_bundled_shell",
                "the_bundled_shell_links_the_app_stylesheet_then_generic_the_selected_definitions_and_the_custom_override",
                "the_inline_script_extractor_fails_closed_on_0_and_on_2_inline_scripts_and_yields_one_hash_for_the_real_shell",
            ),
        )
        for ((suite, names) in tests) {
            for (name in names) {
                val output = ByteArrayOutputStream()
                try {
                    cargo(
                        "test", "--release", "-p", "plainbase-testkit", "--test", suite, name, "--", "--ignored", "--exact",
                        output = output,
                    )
                } finally {
                    logger.lifecycle(output.toString(Charsets.UTF_8).trimEnd())
                }
                if (output.toString(Charsets.UTF_8).lineSequence().none { it.startsWith("test result: ok. 1 passed; 0 failed;") }) {
                    throw GradleException("Cargo test $suite::$name did not pass exactly one test")
                }
            }
        }
        val binary = executable.get().asFile
        val result = execOperations.exec {
            workingDir(workspaceDirectory.get().asFile)
            commandLine("python3", smokeScript.get().asFile, binary, frontendDist.get().asFile)
            releaseVersion.orNull?.let { args("--expected-version", it) }
            isIgnoreExitValue = true
        }
        if (result.exitValue != 0) {
            throw GradleException("Release executable smoke failed with exit ${result.exitValue}")
        }
    }
}

val workspace = layout.projectDirectory
val fixtureDist = workspace.dir("crates/plainbase-testkit/fixtures/frontend")
val productionDist = rootProject.layout.projectDirectory.dir("frontend/dist")
val productionSmoke = rootProject.layout.projectDirectory.file("scripts/ci/rust-release-smoke.py")
val cargoOffline = gradle.startParameter.isOffline
val rustCompiler = providers.environmentVariable("RUSTC").getOrElse("rustc")
val cargoTarget = providers.gradleProperty("cargoTarget").orElse(providers.environmentVariable("CARGO_BUILD_TARGET"))
val cargoTargetDirectory = workspace.dir("target")
val hostIsWindows = providers.systemProperty("os.name").get().startsWith("Windows")

val verifyRustToolchain = tasks.register<VerifyRustToolchain>("verifyRustToolchain") {
    group = "verification"
    description = "Checks the installed rustc and cargo against rust-toolchain.toml."
    toolchainFile.set(workspace.file("rust-toolchain.toml"))
    rustcExecutable.set(rustCompiler)
}

tasks.withType<RustCargoTask>().configureEach {
    dependsOn(verifyRustToolchain)
    workspaceDirectory.set(workspace)
    offline.set(cargoOffline)
    rustcExecutable.set(rustCompiler)
}

val cargoLint = tasks.register<LintRustWorkspace>("cargoLint") {
    group = "verification"
    description = "Checks formatting and lints all targets of the Rust workspace."
    frontendDist.set(fixtureDist)
}

val cargoTest = tasks.register<TestRustWorkspace>("cargoTest") {
    group = "verification"
    description = "Tests the Rust workspace."
    frontendDist.set(fixtureDist)
    mustRunAfter(cargoLint)
}

tasks.register("cargoCheck") {
    group = "verification"
    description = "Checks formatting, lints all targets, and tests the Rust workspace."
    dependsOn(cargoLint, cargoTest)
}

val releaseBinary = tasks.register<BuildRustRelease>("releaseBinary") {
    group = "build"
    description = "Builds the Plainbase Rust release executable with the production frontend."
    dependsOn(":frontend:npmBuild")
    frontendDist.set(productionDist)
    targetDirectory.set(cargoTargetDirectory)
    targetTriple.set(cargoTarget)
    releaseVersion.set(providers.gradleProperty("releaseVersion").orElse(providers.environmentVariable("PLAINBASE_RELEASE_VERSION")))
    val triple = cargoTarget.orNull
    val outputDirectory = if (triple == null) cargoTargetDirectory else cargoTargetDirectory.dir(triple)
    val windowsTarget = triple?.contains("-windows-") ?: hostIsWindows
    val binaryName = if (windowsTarget) "plainbase.exe" else "plainbase"
    executable.set(outputDirectory.file("release/$binaryName"))
    outputs.upToDateWhen { false } // Cargo fingerprints sibling inputs and the compiler environment.
}

tasks.register<VerifyProductionDist>("productionDistCheck") {
    group = "verification"
    description = "Tests the production frontend bundle and smokes the Rust release executable."
    dependsOn(releaseBinary)
    frontendDist.set(productionDist)
    executable.set(releaseBinary.flatMap { it.executable })
    releaseVersion.set(releaseBinary.flatMap { it.releaseVersion })
    smokeScript.set(productionSmoke)
}

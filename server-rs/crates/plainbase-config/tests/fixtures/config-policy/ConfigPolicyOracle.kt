// JVM oracle for the Rust ports of ConfigValuePolicy.kt and ConfigInputProvenance.kt.
//
// It runs the compiled Kotlin sources, so the frozen rows are what the Kotlin server does. Regenerate from the
// repository root without Gradle (the frozen files came from Kotlin 2.4.20 on JDK 25.0.2). COMPILER and STDLIB are
// kotlin-compiler-embeddable-2.4.20.jar and kotlin-stdlib-2.4.20.jar from the Gradle module cache. ANNOTATIONS and
// COROUTINES are annotations-13.0.jar and kotlinx-coroutines-core-jvm-1.8.0.jar from the same cache. OUT is any empty dir.
//
//   F=server-rs/crates/plainbase-config/tests/fixtures/config-policy
//   C=server/src/main/kotlin/com/plainbase/frameworks/config
//   D=server/src/main/kotlin/com/plainbase/domain
//   java -cp "$COMPILER:$STDLIB:$ANNOTATIONS:$COROUTINES" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler \
//     -no-stdlib -no-reflect -module-name server \
//     -classpath "$STDLIB" -d "$OUT" $F/BuildInfo.kt $F/ConfigPolicyOracle.kt \
//     $C/PlainbaseConfig.kt $C/AuthConfig.kt $C/StorageConfig.kt $C/GitConfig.kt $C/RootsConfig.kt $C/ThemeConfig.kt \
//     $C/ConfigSource.kt $C/ResolvedStatePaths.kt $C/ConfigInputCatalog.kt $C/ConfigValuePolicy.kt \
//     $C/ConfigInputProvenance.kt $D/root/Root.kt $D/root/RootName.kt \
//     $D/root/ReservedSegments.kt $D/page/PageId.kt $D/theming/ThemeSelection.kt \
//     $D/service/AgentDirectCommitDecision.kt $D/content/TreePath.kt $D/content/Nfc.kt $D/repository/ApiTokenRepository.kt
//   java -cp "$OUT:$STDLIB" com.plainbase.frameworks.config.ConfigPolicyOracleKt url > $F/http-url-corpus.tsv
//   java -cp "$OUT:$STDLIB" com.plainbase.frameworks.config.ConfigPolicyOracleKt url-inputs "$F/http-url-tail.hex" \
//     >> $F/http-url-corpus.tsv
//   java -cp "$OUT:$STDLIB" com.plainbase.frameworks.config.ConfigPolicyOracleKt policy > $F/config-policy-jvm.tsv
//
// `url-inputs <file>` recomputes URL rows from one UTF-8 hex input per line, in file order.
// `fuzz <count> <seed>` is a one-off diagnostic that prints unfiltered random rows separately from the frozen corpus.
//
// http-url rows: hex(input), isAbsoluteHttpUrl, isHttpsUrl (T/F), "ok" or "err:<URISyntaxException reason>", then
// hex(URI.getScheme()) and hex(URI.getHost()), "-" for null. Inputs hold no lone surrogate (a Rust string cannot).
// config-policy rows: kind, hex(label), hex(result); a "-" result is Kotlin null. Hex is of the UTF-8 bytes.
package com.plainbase.frameworks.config

import com.plainbase.domain.root.HistoryMode
import com.plainbase.domain.root.Root
import com.plainbase.domain.root.RootBackend
import com.plainbase.domain.root.RootName
import java.io.File
import java.net.URI
import java.net.URISyntaxException
import java.nio.file.Path
import kotlin.random.Random

fun main(args: Array<String>) {
    when (args.firstOrNull()) {
        "url" -> urlCorpus()
        "url-inputs" -> File(args[1]).useLines { lines ->
            lines.forEach { hexInput ->
                val input = hexInput.hexToByteArray().decodeToString(throwOnInvalidSequence = true)
                urlRow(input, outcome(input))
            }
        }
        "policy" -> policyDump()
        "fuzz" -> {
            val random = Random(args[2].toLong())
            repeat(args[1].toInt()) { randomUrl(random).let { urlRow(it, outcome(it)) } }
        }
        else -> error("usage: url | url-inputs <file> | policy | fuzz <count> <seed>")
    }
}

private fun hex(s: String): String = s.toByteArray(Charsets.UTF_8).joinToString("") { "%02x".format(it) }

private fun row(vararg columns: String) = println(columns.joinToString("\t"))

private fun flag(value: Boolean) = if (value) "T" else "F"

// ---- http-url ------------------------------------------------------------------------------------------------------

private data class UrlOutcome(val absolute: Boolean, val https: Boolean, val parsed: String, val scheme: String?, val host: String?)

private fun outcome(input: String): UrlOutcome {
    var scheme: String? = null
    var host: String? = null
    val parsed = try {
        val uri = URI(input)
        scheme = uri.scheme
        host = uri.host
        "ok"
    } catch (e: URISyntaxException) {
        "err:${e.reason}"
    }
    return UrlOutcome(ConfigValuePolicy.isAbsoluteHttpUrl(input), ConfigValuePolicy.isHttpsUrl(input), parsed, scheme, host)
}

private fun urlRow(input: String, o: UrlOutcome) =
    row(hex(input), flag(o.absolute), flag(o.https), o.parsed, o.scheme?.let(::hex) ?: "-", o.host?.let(::hex) ?: "-")

private val authorities = listOf(
    // hostnames and labels
    "example.com", "a", "a.b", "localhost", "LOCALHOST", "a-b.com", "a.b.c.d.e", "xn--bcher-kva.de", "a1.b2.c3",
    "a_b", "a_b.com", "_a.com", "a._b", "a.b_c", "a.b-.c", "a.-b.c", "-a.com", "a-.com", "a..b", "a.", "a.b.", ".a", "..",
    "1a.com", "a.1b", "a.1", "1.a", "a.b.1c", "123", "256", "999999", "minio_local", "s3.us-east-1.amazonaws.com",
    // IPv4
    "1.2.3", "1.2.3.4", "1.2.3.4.", "1.2.3.4.5", "256.1.1.1", "1.2.3.256", "255.255.255.255", "01.02.03.004",
    "0001.2.3.4", "000000001.2.3.4", "1.2.3.0255", "1.2.3.4x", "1.2.3.4_x", "1.2.3.4:80", "1.2.3.4:", "1.2.3.4:80x",
    "1..2.3", "1.2.3.4a.b", "1.2.3.a",
    // IPv6 literals and zone ids
    "[::1]", "[::1]:8080", "[::1]:", "[::1]x", "[::1]:abc", "[::]", "[1:2:3:4:5:6:7:8]", "[1:2:3:4:5:6:7]",
    "[1:2:3:4:5:6:7:8:9]", "[1::2::3]", "[1::]", "[::ffff:1.2.3.4]", "[::1.2.3.4]", "[1:2:3:4:5:6:1.2.3.4]",
    "[1:2:3:4:5:6:7:1.2.3.4]", "[1:2:3:4:5:1.2.3.4]", "[::1.2.3]", "[::1.2.3.256]", "[1::1.2.3.4]", "[12345::]",
    "[1234::]", "[::g]", "[g::]", "[]", "[", "]", "]a", "a]", "a[b", "[::1", "::1", "[::1]]", "[[::1]]", "[::1%en0]",
    "[fe80::1%eth0]", "[fe80::1%eth_0.1]", "[fe80::1%eth-0]", "[fe80::1%]", "[fe80::1%25en0]", "[%en0]",
    "[fe80::1%en0%1]", "[FE80::ABCD]", "[1:2:3:4:5:6:7::]", "[::1:2:3:4:5:6:7]", "[1:2:3:4:5:6:7:8::]",
    "[1:2:3:4:5:6:7:8]:65535", "[::1]:80:90", "[::1]/", "a%en0", "fe80::1", "[1:2:3:4:5:6:7:8%en0]",
    // userinfo
    "user@host", "user:pass@host", "@host", "user@", "us er@host", "us%20er@host", "us%zzer@host", "user@host:80",
    "user@[::1]", "user@[::1]:80", "a@b@c", "user;x@host", "user@1.2.3.4", "user@_x", "é@host", "user@host_x",
    "user[x]@host", "user@host:",
    // ports
    "host:", "host:80", "host:0", "host:00080", "host:65535", "host:65536", "host:2147483647", "host:2147483648",
    "host:99999999999", "host:-1", "host:+80", "host:8a", "host:80:90", "host: 80", "host:٣", "host:８０",
    "host:000000000000000000080",
    // percent escapes
    "host%41", "host%4", "host%zz", "ho%41st.com", "host%", "%41", "%", "host%41:80", "%41%42.com", "a%2Eb",
    // spaces, controls and non-ASCII
    "ex ample.com", "example.com ", " example.com", "exa\tmple.com", "exa\u0000mple", "exa\u007fmple", "exa\u0080mple",
    "exa\u0081mple", "exa\u009fmple", "exa mple", "exa¡mple", "exa mple", "exa mple",
    "exa mple", "exa mple", "exa　mple", "exa​mple", "exa﻿mple", "exa￿mple",
    "exa😀mple", "bücher.de", "例え.jp", "é", "a.é", "é:80",
    // other ASCII punctuation
    "host;x", "host\$", "host,x", "host=x", "host+x", "host!x", "host~x", "host*x", "host'x", "host(x)", "host&x",
    "host\\x", "host|x", "host^x", "host`x", "host{x}", "host\"x", "host<x>", "host.x:80",
)

private val schemes = listOf(
    "http", "https", "HTTP", "Https", "HTTPS", "ftp", "h", "1http", "+http", "ht+tp", "ht-tp", "ht.tp", "ht_tp", "ht tp",
    "httpé", "ht%74p", "a1+-.",
)

private val schemeTails = listOf(
    "://example.com", "://example.com/", ":opaque", ":/path", ":", "://", ":///x", ":////x", "://?q", "://#f", ":?q",
    ":#f", "://example.com:", ":opa que", ":%zz", ":é",
)

private val pathTails = listOf(
    "/", "/path", "/pa th", "/p%20ath", "/p%zz", "/p%2", "/p%", "/p?q", "/p?q r", "/p?q%zz", "/p#f", "/p#f#g", "/p#f r",
    "/p#%zz", "?q", "#f", "#", "?", "?#", "/é", "/ ", "/\u0085", "/😀", "/a|b", "/[x]", "/a]", "/{x}",
    "/a\\b", "/a^b", "/a`b", "/a\"b", "/a<b>", "/;p=1", "/:@&=+\$,", "/-_.!~*'()", "?[]", "#[]", "?%41", "/\t", "/\n",
    "/\r", "//double", "/./x", "/../x",
)

private val wholeInputs = listOf(
    "", " ", "http", "http:", "http:/", "http://", "http:///", "http:////x", "http:x", "https:example.com",
    "//example.com", "///x", "/relative", "relative", "example.com", "example.com:80", "localhost:8080", "http//x",
    "http:/x", "http:\\\\x", "#", "?", ":", ":x", "://x", "http://#", "http://?", "http:#f", "http:?q", "http://x#",
    "http://x?", " http://x", "http://x ", "http://x\n", "\nhttp://x", "http://x/\u0000", "mailto:a@b.c",
    "urn:isbn:0451450523", "file:///etc/passwd", "file://host/x", "http:/\u0000", "https://s3.example.com",
    "https://s3.example.com/", "https://unique@example.com", "https://example.com?x", "https://example.com#x",
    "http://127.0.0.1:9000", "http://[::1]:9000/bucket", "https://example.com:443/",
    "https://bucket.s3.us-east-1.amazonaws.com", "http://minio:9000", "http://minio_local:9000", "not-a-url",
    "http://secret@example.com", "https://[bad", "https://example.com",
)

private val fragments = listOf(
    "a", "z", "Q", "0", "9", "1.2.3.4", "255", "256", "ffff", ".", "-", "_", "~", "@", ":", "::", "[", "]", "%", "%41",
    "%4", "%zz", "/", "?", "#", " ", "\t", "\u0000", "\u007f", "\u0080", " ", "é", "😀", " ",
    "　", "!", "\$", "&", "'", "(", ")", "*", "+", ",", ";", "=", "\\", "|", "^", "`", "{", "}", "\"", "<", ">",
    "%en0", "x--y", "65535", "99999999999", "::1", "fe80", "xn--", "http", "https",
)

private val prefixes = listOf("http://", "https://", "http://[", "https://user@", "HTTP://", "http:", "https:/", "", "ftp://", "//")

private fun randomUrl(random: Random): String = buildString {
    append(prefixes[random.nextInt(prefixes.size)])
    repeat(1 + random.nextInt(10)) { append(fragments[random.nextInt(fragments.size)]) }
}

private fun urlCorpus() {
    val inputs = linkedSetOf<String>()
    authorities.forEach { inputs += listOf("http://$it", "http://$it/x?q#f", "https://$it") }
    schemes.forEach { scheme -> schemeTails.forEach { inputs += scheme + it } }
    pathTails.forEach { inputs += "https://example.com$it" }
    inputs += wholeInputs
    inputs.forEach { urlRow(it, outcome(it)) }
    // Seeded random inputs, at most three per distinct outcome, so new rows add outcomes rather than bulk.
    val random = Random(20261112)
    val perOutcome = mutableMapOf<String, Int>()
    repeat(400_000) {
        val input = randomUrl(random)
        if (input in inputs) return@repeat
        val o = outcome(input)
        val signature = "${o.absolute}|${o.https}|${o.parsed}|${o.scheme == null}|${o.host == null}"
        val seen = perOutcome.getOrDefault(signature, 0)
        if (seen < 3) {
            perOutcome[signature] = seen + 1
            inputs += input
            urlRow(input, o)
        }
    }
}

// ---- config-policy -------------------------------------------------------------------------------------------------

private fun input(id: String): ConfigInput {
    ConfigInputCatalog.Setting.entries.firstOrNull { it.id == id }?.let { return it }
    val policy = "auth.agentDirectCommit.roots."
    if (id.startsWith(policy)) return ConfigInputCatalog.RootPolicy(RootName.require(id.removePrefix(policy)))
    val (root, field) = id.removePrefix("roots.").split('.')
    return ConfigInputCatalog.RootLeaf(RootName.require(root), ConfigInputCatalog.RootField.entries.single { it.path == field })
}

private val valueKinds = listOf(
    "Text", "Integer", "Bool", "Presence", "ServiceOrigin", "WithheldSensitiveEndpoint", "ThemeRejection", "Absent",
    "TextList", "Labels",
)

private fun value(kind: String): InputValue = when (kind) {
    "Text" -> InputValue.Text("text")
    "Integer" -> InputValue.Integer(7)
    "Bool" -> InputValue.Bool(true)
    "Presence" -> InputValue.Presence(true)
    "ServiceOrigin" -> InputValue.ServiceOrigin("https://s3.example.com")
    "WithheldSensitiveEndpoint" -> InputValue.WithheldSensitiveEndpoint(true)
    "ThemeRejection" -> InputValue.ThemeRejection(ThemeRejectionReason.NOT_A_LEAF, null)
    "Absent" -> InputValue.Absent
    "TextList" -> InputValue.TextList(listOf("a"))
    "Labels" -> InputValue.Labels(mapOf("a" to "b"))
    else -> error(kind)
}

private fun records(spec: String): List<ConfigInputRecord> = spec.split(',').filter { it.isNotEmpty() }.map { entry ->
    val (id, source, reason) = entry.split('/')
    ConfigInputRecord(
        input(id), InputSource.valueOf(source), InputValue.Presence(true), InputPathBase.None,
        if (reason == "-") null else IgnoredInputReason.valueOf(reason),
    )
}

private fun root(name: String, editable: Boolean) =
    Root(RootName.require(name), RootBackend.Local(Path.of("/roots", name)), editable, HistoryMode.OFF)

private fun config(
    storage: StorageConfig = StorageConfig(),
    contentDirSource: ConfigSource = ConfigSource.DEFAULT,
    auth: AuthConfig = AuthConfig(),
    roots: RootsConfig? = null,
    theme: ThemeConfig = ThemeConfig(),
): PlainbaseConfig {
    val base = PlainbaseConfig(
        Path.of("/content"), Path.of("/data"), "127.0.0.1", 8080,
        storage = storage, contentDirSource = contentDirSource, auth = auth, theme = theme,
    )
    return if (roots == null) base else base.copy(roots = roots)
}

private fun nonEmpty(spec: String, separator: Char) = spec.split(separator).filter { it.isNotEmpty() }

// "<roots>;<primary globs>;<by-root>": roots "name:T|F" by ',', globs by ',', by-root "name=glob,glob" by '|'.
private fun globConfig(spec: String): PlainbaseConfig {
    val (rootsSpec, primary, byRoot) = spec.split(';')
    val auth = AuthConfig(
        agentDirectCommitGlobs = primary.split(',').filter { it.isNotEmpty() },
        agentDirectCommitGlobsByRoot = nonEmpty(byRoot, '|').associate { entry ->
            val (name, globs) = entry.split('=')
            RootName.require(name) to nonEmpty(globs, ',')
        },
    )
    val roots = nonEmpty(rootsSpec, ',').map { entry -> entry.split(':').let { (name, editable) -> root(name, editable == "T") } }
    return config(auth = auth, roots = roots.takeIf { it.isNotEmpty() }?.let { RootsConfig.of(it, RootsOrigin.EXPLICIT) })
}

private fun policyDump() {
    fun dump(kind: String, label: String, result: String?) = row(kind, hex(label), result?.let(::hex) ?: "-")

    dump("enum", "InputSource", InputSource.entries.joinToString(","))
    dump("enum", "IgnoredInputReason", IgnoredInputReason.entries.joinToString(","))
    dump("enum", "InputVerification", InputVerification.entries.filterNot { it == InputVerification.LITERAL_INPUTS }.joinToString(","))

    val ids = listOf(
        "host", "auth.proxySecret", "PLAINBASE_S3_ACCESS_KEY_ID", "storage.object.endpoint", "theme.light",
        "roots.docs.path", "auth.agentDirectCommit.roots.docs",
    )
    ids.forEach { id ->
        valueKinds.forEach { kind ->
            val result = try {
                ConfigInputRecord(input(id), InputSource.ENVIRONMENT, value(kind))
                "OK"
            } catch (e: IllegalArgumentException) {
                "ERR:${e.message}"
            }
            dump("record", "$id|$kind", result)
        }
    }
    listOf(
        "",
        "host/ENVIRONMENT/-",
        "host/ENVIRONMENT/-,port/ENVIRONMENT/-,host/ENVIRONMENT/-",
        "port/ENVIRONMENT/-,DATA_DIR/ENVIRONMENT/-,auth.mode/ENVIRONMENT/-",
        "DATA_DIR/ENVIRONMENT/-,contentDir/ENVIRONMENT/DECLARED_PRIMARY,auth.proxySecret/ENVIRONMENT/NON_PROXY_AUTH," +
            "port/OPERATOR_FILE/-,theme.light/ENVIRONMENT/-,roots.docs.path/ENVIRONMENT/-," +
            "auth.agentDirectCommit.roots.docs/ENVIRONMENT/-,HOME/ENVIRONMENT/-,storage.object.endpoint/ENVIRONMENT/-," +
            "PLAINBASE_S3_ACCESS_KEY_ID/ENVIRONMENT/LOCAL_STORAGE,host/DEFAULT/-,auth.mode/MANAGED_FILE/-," +
            "git.authorName/CANDIDATE_ROOTS/-,git.authorEmail/ENVIRONMENT/HISTORY_DISABLED," +
            "storage.backend/ENVIRONMENT/OBJECT_STORAGE,PLAINBASE_S3_SECRET_ACCESS_KEY/ENVIRONMENT/-",
    ).forEach { spec ->
        val provenance = ConfigInputProvenance(
            records(spec), InputVerification.RESOLVED_UNVERIFIED_EXTERNAL_DEPENDENCIES, Path.of("/cwd"), "explicit",
        )
        dump("required", spec, provenance.requiredEnvironmentNames.joinToString(","))
    }

    // "<key>|<REASON>|<valueType or ->", several joined by ';'.
    val themeSpecs = buildList {
        listOf("theme", "theme.light", "theme.dark", "themes.other").forEach { key ->
            ThemeRejectionReason.entries.forEach { reason -> listOf("-", "STRING").forEach { add("$key|$reason|$it") } }
        }
        add("")
        add("theme.light|NULL|-;theme|NOT_A_BLOCK|OBJECT;theme.dark|BLANK|-")
    }
    themeSpecs.forEach { spec ->
        val rejections = nonEmpty(spec, ';').map { entry ->
            val (key, reason, type) = entry.split('|')
            ThemeKeyRejection(key, ThemeRejectionReason.valueOf(reason), type.takeIf { it != "-" })
        }
        dump("theme", spec, ConfigValuePolicy.themeWarnings(config(theme = ThemeConfig(rejections = rejections))).joinToString("\n"))
    }

    StorageBackend.entries.forEach { backend ->
        listOf("", "PLAINBASE_S3_ENDPOINT,PLAINBASE_S3_PATH_STYLE", "storage.object.bucket").forEach { keys ->
            ConfigSource.entries.forEach { source ->
                val storage = StorageConfig(backend = backend, ignoredObjectKeys = nonEmpty(keys, ','))
                dump(
                    "storage", "$backend|$keys|$source",
                    ConfigValuePolicy.storageWarnings(config(storage = storage, contentDirSource = source)).joinToString("\n"),
                )
            }
        }
    }

    listOf(true, false).forEach { declared ->
        ConfigSource.entries.forEach { source ->
            val roots = RootsConfig.of(listOf(root("docs", true)), RootsOrigin.EXPLICIT, declared)
            dump("contentdir", "$declared|$source", ConfigValuePolicy.ignoredContentDirWarning(config(contentDirSource = source, roots = roots)))
        }
    }

    listOf(
        "docs:T,archive:F;;archive=**",
        "docs:F,archive:T;**;",
        "docs:F,archive:F;**;archive=**",
        "docs:F,archive:F;;archive=|docs=drafts/**",
        "docs:F,archive:F;;",
        "zeta:F,docs:F,alpha:F;x/**;alpha=**|zeta=**",
        "docs:T,archive:F;**;archive=",
        "docs:F;;docs=**",
        "docs:F;;nosuch=**",
        "docs:T,archive:T;**;archive=**",
    ).forEach { spec -> dump("editable", spec, ConfigValuePolicy.editableGlobWarnings(globConfig(spec)).joinToString("\n")) }

    listOf(
        ";notes/**,guides/*.md;",
        ";;",
        ";notes/**;archive=2024/**",
        ";;docs=drafts/**|archive=2024/**",
        ";a/**;zeta=z/**|alpha=a/**,b/**|docs=d/**",
        ";archive:2024/**;",
        ";docs/**,secrets/../etc;",
        ";ok/**;archive=a//b",
        ";/lead,trail/;",
        "; ;",
        ";bad//x;archive=../y",
    ).forEach { spec ->
        val result = try {
            "OK:" + ConfigValuePolicy.agentDirectCommitGlobs(globConfig(spec)).joinToString(",") { it.root.value }
        } catch (e: IllegalArgumentException) {
            "ERR:${e.message}"
        }
        dump("globs", spec, result)
    }

    dump(
        "equality", "labels-reordered",
        (InputValue.Labels(linkedMapOf("a" to "1", "b" to "2")) == InputValue.Labels(linkedMapOf("b" to "2", "a" to "1"))).toString(),
    )
    dump("equality", "textlist-reordered", (InputValue.TextList(listOf("a", "b")) == InputValue.TextList(listOf("b", "a"))).toString())

    // UTF-16 units from 0x80 that java.net.URI refuses unescaped: Character.isSpaceChar or Character.isISOControl.
    (0x80..0xFFFF).forEach { unit ->
        val c = unit.toChar()
        if (Character.isSpaceChar(c) || Character.isISOControl(c)) dump("invisible", "%04x".format(unit), "1")
    }
}

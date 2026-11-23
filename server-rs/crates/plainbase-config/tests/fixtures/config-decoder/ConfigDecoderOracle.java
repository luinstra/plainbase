// Regenerate from the repository root with zsh -e, JDK 25, Kotlin 2.4.20 and Typesafe Config 1.4.9:
//   OUT=server-rs/target/config-decoder-oracle
//   FIXTURES=server-rs/crates/plainbase-config/tests/fixtures/config-decoder
//   CACHE=$HOME/.gradle/caches/modules-2/files-2.1
//   COMPILER=$(find "$CACHE/org.jetbrains.kotlin/kotlin-compiler-embeddable/2.4.20" -name 'kotlin-compiler-embeddable-2.4.20.jar')
//   STDLIB=$(find "$CACHE/org.jetbrains.kotlin/kotlin-stdlib/2.4.20" -name 'kotlin-stdlib-2.4.20.jar')
//   ANNOTATIONS=$(find "$CACHE/org.jetbrains/annotations/13.0" -name 'annotations-13.0.jar')
//   COROUTINES=$(find "$CACHE/org.jetbrains.kotlinx/kotlinx-coroutines-core-jvm/1.11.0" -name 'kotlinx-coroutines-core-jvm-1.11.0.jar')
//   CONFIG=$(find "$CACHE/com.typesafe/config/1.4.9" -name 'config-1.4.9.jar')
//   LOGGING=$(find "$CACHE/io.github.oshai/kotlin-logging-jvm/8.0.4" -name 'kotlin-logging-jvm-8.0.4.jar')
//   K=server/src/main/kotlin/com/plainbase
//   C=$K/frameworks/config
//   D=$K/domain
//   mkdir -p "$OUT"
//   printf '%s\n' 'package com.plainbase.frameworks.filesystem' 'import com.plainbase.domain.content.Nfc' > "$OUT/LiteralPrefix.kt"
//   sed -n '/^internal fun literalPrefix(/,/^}/p' "$K/frameworks/filesystem/LocalContentPolicy.kt" >> "$OUT/LiteralPrefix.kt"
//   java -cp "$COMPILER:$STDLIB:$ANNOTATIONS:$COROUTINES" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler -no-stdlib -no-reflect \
//     -classpath "$STDLIB:$ANNOTATIONS:$CONFIG:$LOGGING" -d "$OUT" \
//     server-rs/crates/plainbase-config/tests/fixtures/config-policy/BuildInfo.kt \
//     "$C"/{ConfigDecoder,ConfigInputCatalog,ConfigInputProvenance,ConfigValuePolicy,ConfigLoader,CompanionEligibility,InvocationInputs}.kt \
//     "$C"/{PlainbaseConfig,AuthConfig,StorageConfig,GitConfig,RootsConfig,ThemeConfig,ConfigSource,ResolvedStatePaths,ManagedRootsFile}.kt \
//     "$K"/frameworks/filesystem/FileAtomics.kt "$OUT/LiteralPrefix.kt" "$K"/frameworks/net/RemoteAddress.kt \
//     "$D"/root/{Root,RootName,ReservedSegments,RootRegistry,RootedPath}.kt "$D"/page/PageId.kt \
//     "$D"/content/{Nfc,TreePath}.kt "$D"/discussion/{DiscussionIds,DiscussionLayout}.kt \
//     "$D"/repository/ApiTokenRepository.kt "$D"/service/AgentDirectCommitDecision.kt "$D"/theming/ThemeSelection.kt
//   javac -encoding UTF-8 -cp "$OUT:$STDLIB:$CONFIG" -d "$OUT" "$FIXTURES/ConfigDecoderOracle.java"
//   java -cp "$OUT:$STDLIB:$CONFIG:$LOGGING" ConfigDecoderOracle > "$OUT/jvm.tsv"
//   cp "$OUT/jvm.tsv" "$FIXTURES/jvm.tsv"
//
// The recipe extracts the decoder's pure literalPrefix helper verbatim to avoid linking the filesystem store.
// Columns: category, id, operation, path, hex(HOCON), env name or -, hex(env value) or -, result tag, result fields.
// Result fields are hex for text, list members, JVM exception class and message, theme leaves/rejections and label
// pairs. Integers, booleans and ConfigValueType names are literal. The - marker denotes a missing optional field.
// Every input is synthetic. The oracle reads neither the process environment nor any operator configuration.

import com.plainbase.frameworks.config.*;
import com.typesafe.config.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.*;

public final class ConfigDecoderOracle {
    private static final Path CWD = Path.of("/invocation");
    private static final ConfigParseOptions OPTIONS =
        ConfigParseOptions.defaults().setOriginDescription("plainbase.conf");
    private static final String PORT = "PLAINBASE_PORT";
    private static final String ASSET = "PLAINBASE_MAX_ASSET_BYTES";
    private static final String INSECURE = "PLAINBASE_INSECURE_HTTP";

    private record Theme(String light, String dark, List<ThemeKeyRejection> rejections) {}
    private record Labels(Map<String, String> entries) {}

    private static String hex(String value) {
        return value == null ? "-" : HexFormat.of().formatHex(value.getBytes(StandardCharsets.UTF_8));
    }

    private static void getter(String category, String id, String operation, String spelling) {
        row(category, id, operation, "value", spelling == null ? "" : "value = " + spelling, null, null);
    }

    private static void decoder(String category, String id, String path, String hocon) {
        row(category, id, "decode", path, hocon, null, null);
    }

    private static void override(String category, String id, String path, String hocon, String key, String value) {
        row(category, id, "decode", path, hocon, key, value);
    }

    private static void row(String category, String id, String operation, String path, String hocon,
                            String envName, String envValue) {
        List<String> columns = new ArrayList<>(List.of(
            category, id, operation, path, hex(hocon), Objects.toString(envName, "-"), hex(envValue)));
        try {
            Config file = ConfigFactory.parseString(hocon, OPTIONS).resolve(ConfigResolveOptions.noSystem());
            Map<String, String> env = envName == null ? Map.of("DATA_DIR", "/state")
                : Map.of("DATA_DIR", "/state", envName, envValue);
            Object value = switch (operation) {
                case "getString" -> file.getString(path);
                case "getInt" -> file.getInt(path);
                case "getLong" -> file.getLong(path);
                case "getStringList" -> file.getStringList(path);
                case "hasPath" -> file.hasPath(path);
                case "getIsNull" -> file.getIsNull(path);
                case "decode" -> decode(file, env, path);
                default -> throw new AssertionError("Unknown operation " + operation);
            };
            appendResult(columns, value);
        } catch (ConfigException | IllegalArgumentException e) {
            columns.addAll(List.of("error", hex(e.getClass().getName()), hex(e.getMessage())));
        }
        System.out.println(String.join("\t", columns));
    }

    private static Object decode(Config file, Map<String, String> env, String path) {
        var sources = new ConfigSources(file, ConfigFactory.empty(), InputSource.MANAGED_FILE,
            InputVerification.RESOLVED_UNVERIFIED_EXTERNAL_DEPENDENCIES);
        var decoded = ConfigDecoder.INSTANCE.decode(env, sources, CWD);
        var config = decoded.getConfig();
        return switch (path) {
            case "host" -> config.getHost();
            case "contentDir" -> config.getContentDir().toString();
            case "port" -> config.getPort();
            case "maxAssetBytes" -> config.getMaxAssetBytes();
            case "auth.insecureHttp" -> config.getAuth().getInsecureHttp();
            case "auth.mcpAllowedHosts" -> config.getAuth().getMcpAllowedHosts();
            case "theme" -> new Theme(themeLeaf(decoded, "theme.light"), themeLeaf(decoded, "theme.dark"),
                config.getTheme().getRejections());
            case "roots.docs.folderLabels" -> new Labels(config.getRoots().getPrimary().getFolderLabels());
            default -> throw new AssertionError("Unknown decoded setting " + path);
        };
    }

    private static String themeLeaf(DecodedConfiguration decoded, String path) {
        for (var record : decoded.getProvenance().getRecords()) {
            if (record.getInput().getId().equals(path) && record.getValue() instanceof InputValue.Text text) {
                return text.getValue();
            }
        }
        return null;
    }

    private static void appendResult(List<String> columns, Object value) {
        switch (value) {
            case String text -> columns.addAll(List.of("text", hex(text)));
            case Integer number -> columns.addAll(List.of("int", number.toString()));
            case Long number -> columns.addAll(List.of("long", number.toString()));
            case Boolean flag -> columns.addAll(List.of("bool", flag.toString()));
            case List<?> list -> {
                columns.add("list");
                for (Object member : list) columns.add(hex((String) member));
            }
            case Theme theme -> {
                columns.addAll(List.of("theme", hex(theme.light()), hex(theme.dark())));
                for (var rejection : theme.rejections()) {
                    columns.addAll(List.of(hex(rejection.getKey()), rejection.getReason().name(),
                        Objects.toString(rejection.getValueType(), "-")));
                }
            }
            case Labels labels -> {
                columns.add("labels");
                labels.entries().forEach((key, label) -> columns.addAll(List.of(hex(key), hex(label))));
            }
            case null, default -> throw new AssertionError("Unexpected oracle result");
        }
    }

    private static void getters() {
        for (String operation : List.of("getString", "getInt", "getLong", "getStringList",
                                       "hasPath", "getIsNull")) {
            getter("missing", operation + "-missing", operation, null);
            getter("null", operation + "-null", operation, "null");
        }
        getter("quoted", "string-quoted-null", "getString", "\"null\"");
        getter("native", "has-path", "hasPath", "false");
        getter("native", "is-not-null", "getIsNull", "0");
    }

    private static void selection() {
        decoder("missing", "port-default", "port", "");
        decoder("null", "port-null-default", "port", "port = null");
        decoder("missing", "size-default", "maxAssetBytes", "");
        override("overflow", "env-int-overflow", "port", "", PORT, "2147483648");
        override("shadowing", "env-port-shadows-invalid-file", "port", "port = []", PORT, "8079");
        override("shadowing", "env-empty-host-shadows-file", "host", "host = different.example", "PLAINBASE_HOST", "");
        override("shadowing", "env-bool-shadows-invalid-file", "auth.insecureHttp", "auth.insecureHttp = {}",
            INSECURE, "false");
        override("shadowing", "env-list-shadows-invalid-file", "auth.mcpAllowedHosts", "auth.mcpAllowedHosts = {}",
            "PLAINBASE_MCP_ALLOWED_HOSTS", " first.example, ,second.example,first.example ");
        override("paired-errors", "env-port-error-wins", "port", "port = []", PORT, "invalid-port");
        override("paired-errors", "env-size-error-wins", "maxAssetBytes", "maxAssetBytes = []", ASSET, "0");
        override("paired-errors", "env-bool-error-wins", "auth.insecureHttp", "auth.insecureHttp = {}",
            INSECURE, "invalid-bool");
        // contentDir reads the file eagerly, before resolving even an explicit environment path.
        override("shadowing", "env-content-wins-valid-file", "contentDir", "contentDir = file", "CONTENT_DIR", "env");
        override("shadowing", "env-content-cannot-hide-file-error", "contentDir", "contentDir = []", "CONTENT_DIR", "env");
        String invalidContentPath = "bad\u0000path";
        override("paired-errors", "file-content-error-wins", "contentDir", "contentDir = []", "CONTENT_DIR", invalidContentPath);
        override("path", "env-content-error-alone", "contentDir", "", "CONTENT_DIR", invalidContentPath);
        override("paired-errors", "early-file-error-beats-later-env", "port",
            "auth.insecureHttp = invalid-file-bool", PORT, "invalid-port");
    }

    private static void themeAndLabels() {
        decoder("theme", "theme-missing", "theme", "");
        decoder("theme", "theme-null-parent", "theme", "theme = null");
        decoder("theme", "theme-parent-not-block", "theme", "theme = [paper.css]");
        decoder("theme", "theme-valid", "theme", "theme { light = paper.css, dark = themes/tinted.yml }");
        decoder("theme", "theme-null-and-number", "theme", "theme { light = null, dark = 2024.10 }");
        decoder("theme", "theme-boolean-and-list", "theme", "theme { dark = [], light = true }");
        decoder("theme", "theme-blank-and-override", "theme",
            "theme { dark = themes/CuStOm.css, light = \"\\u001c\\u00a0\" }");
        decoder("theme", "theme-not-a-leaf", "theme", "theme { light = ../paper.css, dark = \" paper.css \" }");
        decoder("theme", "theme-override-and-object", "theme", "theme { light = custom.css, dark = {} }");
        decoder("theme", "theme-suffix-and-line", "theme", "theme { light = style.CSS, dark = \"style.css\\n\" }");

        decoder("labels", "labels-missing", "roots.docs.folderLabels", "");
        labels("labels-null", "null");
        labels("labels-not-object", "[]");
        labels("labels-literal-and-normalized", "{ \"dot.key\" = \" Dot \", \"cafe\\u0301/sub\" = \"Café\" }");
        labels("labels-number-value", "{ docs = 3 }");
        labels("labels-null-value", "{ docs = null }");
        labels("labels-control-value", "{ docs = \"bad\\u0085label\" }");
        labels("labels-blank-value", "{ docs = \"\\u00a0 \" }");
        labels("labels-glob-key", "{ \"a/*\" = Docs }");
        labels("labels-absolute-key", "{ \"/docs\" = Docs }");
        labels("labels-invalid-segment", "{ \"a/../b\" = Docs }");
        labels("labels-error-order", "{ z = 3, a = \" \" }");
        labels("labels-duplicate-nfc", "{ \"cafe\\u0301\" = First, \"café\" = Second }");
    }

    private static void labels(String id, String value) {
        decoder("labels", id, "roots.docs.folderLabels", "roots.docs { path = /docs, folderLabels = " + value + " }");
    }

    public static void main(String[] args) {
        getters();
        selection();
        themeAndLabels();
    }
}

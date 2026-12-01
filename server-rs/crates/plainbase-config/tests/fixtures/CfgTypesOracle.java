// From the repository root, use the Kotlin compile command in config-policy/ConfigPolicyOracle.kt to populate OUT.
//   F=server-rs/crates/plainbase-config/tests/fixtures
//   javac -cp "$OUT:$STDLIB" -d "$OUT" "$F/CfgTypesOracle.java"
//   java -cp "$OUT:$STDLIB" CfgTypesOracle > "$F/cfg-types-jvm.tsv"
// The Kotlin sources use a BuildInfo stub because this oracle does not dump VERSION.
import com.plainbase.frameworks.config.*;
import com.plainbase.domain.root.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;

public final class CfgTypesOracle {
    static String hex(String s) {
        if (s == null) return "-";
        return HexFormat.of().formatHex(s.getBytes(java.nio.charset.StandardCharsets.UTF_8));
    }
    static void row(String kind, String label, String result) {
        System.out.println(kind + "\t" + hex(label) + "\t" + hex(result));
    }
    static Root root(String name) throws Exception {
        Constructor<?> c = Arrays.stream(Root.class.getDeclaredConstructors())
            .filter(x -> x.getParameterCount() == 9).findFirst().orElseThrow();
        c.setAccessible(true);
        return (Root)c.newInstance(name, new RootBackend.Local(Path.of("/roots", name)), true,
            HistoryMode.OFF, null, null, List.of(), Map.of(), true);
    }
    static void refusal(String names) throws Exception {
        List<Root> roots = new ArrayList<>();
        if (!names.isEmpty()) for (String name : names.split(",")) roots.add(root(name));
        try {
            RootsConfig.Companion.of(roots, RootsOrigin.EXPLICIT, true, Set.of());
            row("roots", names, "OK");
        } catch (IllegalArgumentException e) {
            row("roots", names, e.getMessage());
        }
    }
    public static void main(String[] args) throws Exception {
        for (String value : new String[]{null, "", " \t", "\u001cOFF\u001f", "bUilTIn", "bu\u0130lt\u0131n",
                "\u00a0proxy\u3000", "\u0085", "nonsense", "\nNoPe\r", "OFF\u0000", "LOCAL", "ObJeCt", " object "}) {
            try { row("auth", value, "OK:" + AuthMode.Companion.parse(value)); }
            catch (IllegalArgumentException e) { row("auth", value, "ERR:" + e.getMessage()); }
            try { row("storage", value, "OK:" + StorageBackend.Companion.parse(value)); }
            catch (IllegalArgumentException e) { row("storage", value, "ERR:" + e.getMessage()); }
        }
        // Pin every non-ASCII BMP character that equals an enum letter under the JDK's ignoreCase.
        for (char letter : "OFFBUILTINPROXYLOCALOBJECT".toCharArray()) {
            for (int c = 128; c <= 0xffff; c++) {
                if (String.valueOf(letter).equalsIgnoreCase(String.valueOf((char)c)))
                    row("case", String.valueOf(letter), Integer.toHexString(c));
            }
        }
        for (String names : new String[]{"", "zeta", "docs,zeta,alpha,zeta,alpha", "docs,zeta,alpha,alpha,zeta",
                "docs,assets,api", "docs,api,assets", "docs,api,api", "api,api", "docs,docs", "docs,zeta"}) refusal(names);
        for (StorageBackend backend : StorageBackend.values()) {
            for (String bucket : new String[]{null, "", "bucket ü"}) {
                StorageConfig storage = new StorageConfig(backend, null, bucket, "auto", "prefix/ü/", true, 60,
                    null, null, List.of());
                RootsConfig roots = RootsConfig.Companion.synthesized(Path.of("/content ü /../raw"), storage);
                Root p = roots.getPrimary();
                String location = p.getBackend() instanceof RootBackend.Local l ? "local:" + l.getPath()
                    : "object:" + ((RootBackend.Object)p.getBackend()).getBucket() + ":" + ((RootBackend.Object)p.getBackend()).getPrefix();
                row("synthesis", backend + ":" + (bucket == null ? "<null>" : bucket),
                    roots.getOrigin() + ":" + roots.getPrimaryDeclared() + ":" + roots.getList().size() + ":"
                    + roots.getExtras().size() + ":" + roots.getManaged().size() + ":" + p.getEditable() + ":"
                    + p.getHistory() + ":" + p.getDiscussionsEnabled() + ":" + location);
            }
        }
        for (ConfigInputCatalog.Setting s : ConfigInputCatalog.Setting.values()) {
            if (s == ConfigInputCatalog.Setting.LOCAL_ENABLED) continue;
            row("setting", s.name(), String.join("|", Objects.toString(s.getEnvName(), "-"),
                Objects.toString(s.getFilePath(), "-"), s.getId(), s.getCategory().name(),
                s.getSensitivity().name(), s.getPathRelevance().name()));
        }
        for (String[] e : new String[][]{{"DATA_DIR", "bad\u0000data"}, {"HOME", "bad\u0000home"},
                {"HOME", "relative"}, {"DATA_DIR", "\u001c"}, {"DATA_DIR", "\u0085"},
                {"DATA_DIR", "a//./b/../../c"}, {"HOME", "/a/../../home ü "}}) {
            try {
                ResolvedStatePaths p = ResolvedStatePathsKt.resolveStatePaths(Map.of(e[0], e[1]), Path.of("/launch/../cwd"));
                row("state", e[0] + ":" + e[1], "OK:" + p.getDataDir() + ":" + p.getInvocationCwd() + ":" + p.getSource().getWireName() + ":" + p.getPathMode());
            } catch (IllegalArgumentException x) {
                row("state", e[0] + ":" + e[1], x.getClass().getSimpleName() + ":" + x.getMessage());
            }
        }
    }
}

// Runs the actual compiled TransportSecurityPolicy against directly constructed configs.
// Regenerate from the repository root (Kotlin 2.4.20 and JDK 25):
//   OUT=server-rs/target/transport-oracle
//   CACHE=$HOME/.gradle/caches/modules-2/files-2.1
//   COMPILER=$(find "$CACHE/org.jetbrains.kotlin/kotlin-compiler-embeddable/2.4.20" -name '*.jar')
//   STDLIB=$(find "$CACHE/org.jetbrains.kotlin/kotlin-stdlib/2.4.20" -name '*.jar')
//   ANNOTATIONS=$(find "$CACHE/org.jetbrains/annotations/13.0" -name '*.jar')
//   COROUTINES=$(find "$CACHE/org.jetbrains.kotlinx/kotlinx-coroutines-core-jvm/1.11.0" -name '*.jar')
//   C=server/src/main/kotlin/com/plainbase/frameworks/config
//   D=server/src/main/kotlin/com/plainbase/domain
//   mkdir -p "$OUT"
//   java -cp "$COMPILER:$STDLIB:$ANNOTATIONS:$COROUTINES" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler -no-stdlib -no-reflect \
//     -classpath "$STDLIB:$ANNOTATIONS" -d "$OUT" \
//     server-rs/crates/plainbase-config/tests/fixtures/config-policy/BuildInfo.kt \
//     $C/PlainbaseConfig.kt $C/AuthConfig.kt $C/StorageConfig.kt $C/GitConfig.kt $C/RootsConfig.kt \
//     $C/ThemeConfig.kt $C/ConfigSource.kt $C/TransportSecurityPolicy.kt \
//     server/src/main/kotlin/com/plainbase/frameworks/net/RemoteAddress.kt \
//     $D/root/Root.kt $D/root/RootName.kt $D/root/ReservedSegments.kt $D/page/PageId.kt $D/theming/ThemeSelection.kt
//   javac -cp "$OUT:$STDLIB" -d "$OUT" server-rs/crates/plainbase-config/tests/fixtures/transport/TransportOracle.java
//   java -cp "$OUT:$STDLIB" TransportOracle > server-rs/crates/plainbase-config/tests/fixtures/transport/jvm.tsv
// Columns: hex(host), port, mode, hex(CIDRs joined by |), hex(secret) or -, insecure,
// hex(host override list), hex(origin override list), hex(refusal) or -, nonloopback,
// secureCookie, hex(effective hosts), hex(effective origins). Lists preserve duplicates.

import com.plainbase.frameworks.config.*;
import java.lang.reflect.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.*;

public final class TransportOracle {
    static String hex(String value) {
        return value == null ? "-" : HexFormat.of().formatHex(value.getBytes(StandardCharsets.UTF_8));
    }
    static String hexList(List<String> values) { return hex(String.join("|", values)); }
    static void dump(String host, int port, AuthMode mode, List<String> cidrs, String secret,
                     boolean insecure, List<String> hosts, List<String> origins) throws Exception {
        AuthConfig auth = new AuthConfig(mode, cidrs, insecure, List.of(), Map.of(), secret,
            "X-Forwarded-User", hosts, origins);
        Constructor<?> constructor = Arrays.stream(PlainbaseConfig.class.getDeclaredConstructors())
            .filter(Constructor::isSynthetic).findFirst().orElseThrow();
        int fields = constructor.getParameterCount() - 2;
        Object[] args = new Object[fields + 2];
        for (int i = 0; i < fields; i++) {
            Class<?> type = constructor.getParameterTypes()[i];
            if (type == long.class) args[i] = 0L;
            else if (type == int.class) args[i] = 0;
        }
        args[0] = Path.of("/tmp/content"); args[1] = Path.of("/tmp/data");
        args[2] = host; args[3] = port; args[7] = auth;
        args[fields] = ((1 << fields) - 1) & ~15 & ~(1 << 7);
        PlainbaseConfig config = (PlainbaseConfig) constructor.newInstance(args);
        Class<?> policy = Class.forName("com.plainbase.frameworks.config.TransportSecurityPolicy");
        Field instance = policy.getField("INSTANCE"); instance.setAccessible(true);
        Method derive = policy.getMethod("derive", PlainbaseConfig.class); derive.setAccessible(true);
        Object result = derive.invoke(instance.get(null), config);
        List<String> output = new ArrayList<>(List.of(hex(host), Integer.toString(port), mode.name(),
            hexList(cidrs), hex(secret), Boolean.toString(insecure), hexList(hosts), hexList(origins)));
        for (String name : List.of("getBindRefusal", "getNonLoopbackBind", "getSecureCookie", "getEffectiveMcpHosts", "getEffectiveMcpOrigins")) {
            Method getter = result.getClass().getMethod(name); getter.setAccessible(true);
            Object value = getter.invoke(result);
            if (value instanceof List<?> list) output.add(hex(String.join("|", list.stream().map(Object::toString).toList())));
            else if (value instanceof Boolean) output.add(value.toString());
            else output.add(hex((String) value));
        }
        System.out.println(String.join("\t", output));
    }
    public static void main(String[] args) throws Exception {
        List<String> empty = List.of();
        for (String host : List.of("127.0.0.1", "localhost", "docs.example.com", "::1", "[::]", "LOCALHOST", "127.1", ""))
            dump(host, 8080, AuthMode.OFF, empty, null, false, empty, empty);
        for (AuthMode mode : AuthMode.values())
            dump("0.0.0.0", 8080, mode, empty, null, false, empty, empty);
        dump("0.0.0.0", 8080, AuthMode.BUILTIN, empty, null, true, empty, empty);
        dump("127.0.0.1", 8080, AuthMode.BUILTIN, List.of("127.0.0.1/32"), null, false, empty, empty);
        dump("0.0.0.0", 8080, AuthMode.PROXY, empty, "secret", true, empty, empty);
        for (String secret : Arrays.asList(null, "", " \t", "\u001c\u001f", "\u0085", "secret"))
            dump("127.0.0.1", 8080, AuthMode.PROXY, List.of("127.0.0.1/32"), secret, false, empty, empty);
        dump("0.0.0.0", 8080, AuthMode.PROXY, List.of("127.0.0.1/32"), "secret", false, empty, empty);
        dump("docs.example.com", 80, AuthMode.BUILTIN, List.of("garbage"), null, false, empty, empty);
        dump("127.0.0.1", -1, AuthMode.OFF, empty, null, false, empty, empty);
        dump("127.0.0.1", 8080, AuthMode.OFF, empty, null, false,
            List.of("proxy.example.com", "proxy.example.com", "docs.example.com"),
            List.of("https://proxy.example.com", "https://proxy.example.com", "https://docs.example.com"));
        dump("localhost", 443, AuthMode.OFF, empty, null, false, List.of("explicit"), empty);
        dump("localhost", 443, AuthMode.OFF, empty, null, false, empty, List.of("https://explicit"));
    }
}

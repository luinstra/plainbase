// Regenerate patcher-oracle.tsv from the repository root with JDK 25 and the cached project jars.
// COMPILER_CP holds Kotlin compiler-embeddable 2.4.20, stdlib 2.4.20, coroutines and annotations.
// TEST_CP holds stdlib 2.4.20, Kotest 6.2.5 JVM jars, coroutines 1.11.0, OpenTest4J 1.3.0 and SnakeYAML 2.7.
// OUT is an empty class output directory. The Kotlin test supplies the generator and referee.
//   F=server-rs/crates/plainbase-domain/tests/fixtures/frontmatter-patcher
//   D=server/src/main/kotlin/com/plainbase/domain
//   T=server/src/test/kotlin/com/plainbase/domain/service
//   java -cp "$COMPILER_CP" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler -jvm-target 25 -no-stdlib -no-reflect \
//     -classpath "$TEST_CP" -d "$OUT" "$D/page/PageId.kt" "$D/page/FrontmatterBlock.kt" \
//     "$D/service/FrontmatterPatcher.kt" "$T/FrontmatterPatcherOracleTest.kt"
//   java -cp "$OUT:$TEST_CP" "$F/PatcherOracle.java" "$F/patcher-oracle.tsv"

import com.plainbase.domain.page.PageId;
import com.plainbase.domain.service.FrontmatterPatcher;
import io.kotest.property.Arb;
import io.kotest.property.PropTestConfig;
import io.kotest.property.PropertyTest1Kt;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.LinkedHashMap;
import java.util.Map;
import kotlin.Unit;
import kotlin.coroutines.EmptyCoroutineContext;
import kotlinx.coroutines.BuildersKt;

class PatcherOracle {
    private static final HexFormat HEX = HexFormat.of();
    private static final int ITERATIONS = 6_000;
    private static final PageId ID = PageId.Companion.require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a");

    public static void main(String[] args) throws Exception {
        var suite = Class.forName("com.plainbase.domain.service.FrontmatterPatcherOracleTestKt");
        var seed = field(suite, "ORACLE_SEED").getLong(null);
        @SuppressWarnings("unchecked")
        var generator = (Arb<String>) field(suite, "blockBodies").get(null);
        var referee = suite.getDeclaredMethod("assertHonestAccept", String.class, byte[].class, PageId.class);
        referee.setAccessible(true);

        var defaults = new PropTestConfig();
        var config = defaults.copy(seed, defaults.getMinSuccess(), defaults.getMaxFailure(),
            defaults.getShrinkingMode(), ITERATIONS, defaults.getListeners(), defaults.getEdgeConfig(),
            defaults.getOutputClassifications(), defaults.getClassificationReporter(), defaults.getConstraints(),
            defaults.getMaxDiscardPercentage(), defaults.getSkipTo(), defaults.getOutputHexForUnprintableChars());
        var patcher = new FrontmatterPatcher();
        // Keep each distinct byte input once, with its multiplicity in the seeded run.
        var cases = new LinkedHashMap<String, Integer>();
        BuildersKt.runBlocking(EmptyCoroutineContext.INSTANCE, (scope, completion) ->
            PropertyTest1Kt.checkAll(config, generator, (context, inner, resume) -> {
                var document = ("---\n" + inner + "\n---\nbody\n").getBytes(StandardCharsets.UTF_8);
                var outcome = outcome(inner, patcher.patch(document, ID), referee);
                var input = HEX.formatHex(inner.getBytes(StandardCharsets.UTF_8));
                cases.merge(input + "\t" + outcome, 1, Integer::sum);
                return Unit.INSTANCE;
            }, completion));
        if (cases.values().stream().mapToInt(Integer::intValue).sum() != ITERATIONS) {
            throw new AssertionError("incomplete Kotest run");
        }

        var lines = new ArrayList<String>();
        lines.add("# occurrences\tinner UTF-8 hex\tKotlin outcome\tpatched document hex (Patched only)");
        for (Map.Entry<String, Integer> entry : cases.entrySet()) {
            lines.add(entry.getValue() + "\t" + entry.getKey());
        }
        Files.writeString(Path.of(args[0]), String.join("\n", lines) + "\n", StandardCharsets.UTF_8);
    }

    private static Field field(Class<?> owner, String name) throws ReflectiveOperationException {
        var field = owner.getDeclaredField(name);
        field.setAccessible(true);
        return field;
    }

    private static String outcome(String inner, FrontmatterPatcher.PatchResult result, Method referee) {
        return switch (result) {
            case FrontmatterPatcher.PatchResult.Patched patched -> {
                // SnakeYAML checks both the original block and the splice before any bytes are frozen.
                try {
                    referee.invoke(null, inner, patched.getBytes(), ID);
                } catch (ReflectiveOperationException failure) {
                    throw new AssertionError("Kotlin's YAML referee rejected a splice", failure);
                }
                yield "Patched\t" + HEX.formatHex(patched.getBytes());
            }
            case FrontmatterPatcher.PatchResult.AlreadyPresent ignored -> "AlreadyPresent";
            case FrontmatterPatcher.PatchResult.Refused refused -> refused.getReason().name();
            default -> throw new AssertionError("unknown patch outcome: " + result);
        };
    }
}

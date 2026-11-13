// Regenerate with JDK 25 and kotlin-stdlib 2.4.20:
// java -cp "$KOTLIN_STDLIB" DurationOracle.java > duration.tsv
import kotlin.time.DurationKt;
import kotlin.time.DurationUnit;

class DurationOracle {
    public static void main(String[] args) throws Exception {
        var text = kotlin.time.Duration.class.getMethod("toString-impl", long.class);
        long[] cases = {
            0, 1, 999, 1000, 1001, 1100, 999999, 1000000, 1000001, 1001000, 1100000,
            999999999, 1000000000, 1000000001, 1000001000, 1001000000, 1100000000,
            60000000000L, 60000000001L, 3600000000000L, 3601000000000L,
            3660000000000L, 86400000000000L, 86400000000001L, 90000000000000L,
            90061001000000L
        };
        for (long nanos : cases) {
            long duration = DurationKt.toDuration(nanos, DurationUnit.NANOSECONDS);
            System.out.println(nanos + "\t" + text.invoke(null, duration));
        }
    }
}

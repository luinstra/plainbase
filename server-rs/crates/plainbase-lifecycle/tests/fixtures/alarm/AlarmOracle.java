import java.util.concurrent.TimeUnit;

/**
 * Regenerate from the repository root with a JDK supporting single-file source execution:
 * java server-rs/crates/plainbase-lifecycle/tests/fixtures/alarm/AlarmOracle.java > server-rs/crates/plainbase-lifecycle/tests/fixtures/alarm/numerics.tsv
 * Uses the JVM scheduled executor's nonpositive-delay handling, TimeUnit conversion, and
 * the alarm's signed multiplication and duration-formatting expressions.
 */
class AlarmOracle {
    public static void main(String[] args) {
        long[] cases = {-1000, -1, 0, 1, 10, 500, 1000,
            Long.MAX_VALUE / 1_000_000, Long.MAX_VALUE / 1_000_000 + 1, Long.MAX_VALUE};
        System.out.println("millis\tdelay_nanos\ttwo_grace_duration");
        for (long millis : cases) {
            long doubled = 2 * millis;
            String formatted = doubled % 1000 == 0 ? doubled / 1000 + "s" : doubled + "ms";
            System.out.println(millis + "\t" + TimeUnit.MILLISECONDS.toNanos(Math.max(0, millis)) + "\t" + formatted);
        }
    }
}

import java.util.concurrent.TimeUnit;

/** Numeric expressions from the JVM cleanup warning state, including signed overflow.
 * Regenerate beside this source with:
 * java CompletionWaitOracle.java > numerics.tsv
 * java CompletionWaitOracle.java equal-deadlines > equal-deadlines.log
 */
public class CompletionWaitOracle {
    static long nanos(long millis) {
        return millis >= Long.MAX_VALUE / 1_000_000L ? Long.MAX_VALUE : millis * 1_000_000L;
    }

    static long deadline(long from, long millis) {
        long right = nanos(millis);
        return right > 0 && from > Long.MAX_VALUE - right ? Long.MAX_VALUE : from + right;
    }

    static void row(String op, long left, long right) {
        long answer = switch (op) {
            case "convert" -> nanos(left);
            case "deadline" -> deadline(left, right);
            case "elapsed" -> TimeUnit.NANOSECONDS.toMillis(Math.max(0L, left - right));
            default -> throw new IllegalArgumentException(op);
        };
        System.out.println(op + "\t" + left + "\t" + right + "\t" + answer);
    }

    public static void main(String[] args) {
        if (args.length == 1 && args[0].equals("equal-deadlines")) {
            long bound = 8_000L;
            long elapsed = TimeUnit.NANOSECONDS.toMillis(8_000_000_000L);
            String pending = " while phase 'z-first' has been pending for " + elapsed + "ms";
            // Stable deadline sorting preserves the insertion order within the single group.
            System.out.println("shutdown wait: " + bound + " ms warning" + pending
                + "; phase 'z-first' exceeded its " + bound + "ms forecast after " + elapsed + "ms"
                + "; phase 'a-second' exceeded its " + bound + "ms forecast after " + elapsed + "ms"
                + "; initial aggregate forecast of " + bound + "ms was exceeded after " + elapsed + "ms" + pending);
            return;
        }
        System.out.println("# operation\tleft\tright\texpected");
        row("convert", 0, 0);
        row("convert", 1, 0);
        row("convert", -1, 0);
        row("convert", Long.MAX_VALUE / 1_000_000L - 1, 0);
        row("convert", Long.MAX_VALUE / 1_000_000L, 0);
        row("convert", Long.MIN_VALUE / 1_000_000L - 1, 0);
        row("convert", Long.MIN_VALUE, 0);
        row("deadline", Long.MAX_VALUE - 1_000_000L, 1);
        row("deadline", Long.MAX_VALUE - 999_999L, 1);
        row("deadline", -1, Long.MAX_VALUE);
        row("deadline", Long.MIN_VALUE, -1);
        row("deadline", Long.MIN_VALUE, 0);
        row("elapsed", 999_999L, 0);
        row("elapsed", 1_000_000L, 0);
        row("elapsed", 0, 1_000_000L);
        row("elapsed", Long.MIN_VALUE + 1_000_000L, Long.MAX_VALUE - 999_999L);
        row("elapsed", Long.MAX_VALUE, -1);
        row("elapsed", Long.MAX_VALUE, 0);
    }
}

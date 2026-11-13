import java.io.BufferedWriter;
import java.io.OutputStreamWriter;
import java.nio.charset.StandardCharsets;

/** Run on JDK 25 with kotlin-stdlib 2.4.20 on the classpath; stdout is the differential TSV. */
public final class KotlinTextOracle {
    private static long state = 0x6a09e667f3bcc909L;
    private static long hash = 0xcbf29ce484222325L;

    private static long next() {
        state += 0x9e3779b97f4a7c15L;
        long z = state;
        z = (z ^ (z >>> 30)) * 0xbf58476d1ce4e5b9L;
        z = (z ^ (z >>> 27)) * 0x94d049bb133111ebL;
        return z ^ (z >>> 31);
    }

    private static void digest(String text) {
        for (byte b : (text + "\n").getBytes(StandardCharsets.UTF_8)) {
            hash = (hash ^ Byte.toUnsignedLong(b)) * 0x100000001b3L;
        }
    }

    public static void main(String[] args) throws Exception {
        var out = new BufferedWriter(new OutputStreamWriter(System.out, StandardCharsets.UTF_8));
        for (int i = 0; i < 1_000_000; i++) {
            long bits = next();
            String text = Double.toString(Double.longBitsToDouble(bits));
            digest(text);
            out.write("D\t" + Long.toUnsignedString(bits, 16) + "\t" + text + "\n");
        }
        System.err.printf("double corpus FNV-1a: %016x%n", hash);
        state = 0x6a09e667f3bcc909L;
        hash = 0xcbf29ce484222325L;
        for (int i = 0; i < 10_000; i++) {
            long seconds = Long.remainderUnsigned(next(), 63_113_904_031_622_400L) - 31_557_014_167_219_200L;
            int nanos = (int) Long.remainderUnsigned(next(), 1_000_000_000L);
            String text = new kotlin.time.Instant(seconds, nanos).toString();
            digest(text);
            out.write("I\t" + seconds + "\t" + nanos + "\t" + text + "\n");
        }
        System.err.printf("instant corpus FNV-1a: %016x%n", hash);
        // Explicit numeric edges supplement the random-bit corpus with sparse and rounding-boundary values.
        for (long bits = 0; bits <= 1024; bits++) {
            out.write("D\t" + Long.toUnsignedString(bits, 16) + "\t" + Double.toString(Double.longBitsToDouble(bits)) + "\n");
        }
        for (int exponent = 0; exponent < 2047; exponent++) {
            long base = (long) exponent << 52;
            for (long offset : new long[] {-1, 0, 1}) {
                for (long sign : new long[] {0, Long.MIN_VALUE}) {
                    long bits = (base + offset) | sign;
                    out.write("D\t" + Long.toUnsignedString(bits, 16) + "\t" + Double.toString(Double.longBitsToDouble(bits)) + "\n");
                }
            }
        }
        for (String value : new String[] {"0.001", "1e7", "1e23", "1000000000000000.25"}) {
            double v = Double.parseDouble(value);
            for (double edge : new double[] {Math.nextDown(v), v, Math.nextUp(v), -v}) {
                out.write("D\t" + Long.toUnsignedString(Double.doubleToRawLongBits(edge), 16) + "\t" + Double.toString(edge) + "\n");
            }
        }
        for (long seconds : new long[] {-31_557_014_167_219_200L, -62_198_755_200L, -62_167_219_200L, -1, 0, 253_402_300_800L, 31_556_889_864_403_199L}) {
            for (int nanos : new int[] {0, 1, 1000, 1_000_000, 100_000_000, 123_400_000, 123_456_789, 999_999_999}) {
                out.write("I\t" + seconds + "\t" + nanos + "\t" + new kotlin.time.Instant(seconds, nanos) + "\n");
            }
        }
        out.flush();
    }
}

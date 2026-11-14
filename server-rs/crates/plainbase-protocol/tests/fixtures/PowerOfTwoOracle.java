import java.nio.charset.StandardCharsets;

/** Run with JDK 25; prints the FNV-1a digest of Double.toString for all normal powers of two, both signs. */
class PowerOfTwoOracle {
    public static void main(String[] args) {
        long hash = 0xcbf29ce484222325L;
        int count = 0;
        for (long exponent = 1; exponent <= 2046; exponent++) {
            double positive = Double.longBitsToDouble(exponent << 52);
            for (double value : new double[] {positive, -positive}) {
                for (byte b : (Double.toString(value) + "\n").getBytes(StandardCharsets.UTF_8)) {
                    hash = (hash ^ Byte.toUnsignedLong(b)) * 0x100000001b3L;
                }
            }
            count++;
        }
        System.out.printf("%d powers, both signs: %016x%n", count, hash);
    }
}

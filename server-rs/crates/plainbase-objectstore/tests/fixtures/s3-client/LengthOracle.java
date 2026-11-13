// Regenerate from the worktree root with JDK 25:
// java server-rs/crates/plainbase-objectstore/tests/fixtures/s3-client/LengthOracle.java > server-rs/crates/plainbase-objectstore/tests/fixtures/s3-client/lengths.tsv
// Kotlin toLongOrNull uses the same signed BMP-decimal grammar and range as Long.parseLong.
class LengthOracle {
    public static void main(String[] args) {
        for (String value : new String[] { "missing", "+7", "٧", "-1", "9223372036854775807", "9223372036854775808", "-9223372036854775808", " 7", "7 ", "𝟟" }) {
            String result;
            try { result = Long.toString(Long.parseLong(value)); }
            catch (NumberFormatException exception) { result = "null"; }
            System.out.println(value + "\t" + result);
        }
    }
}

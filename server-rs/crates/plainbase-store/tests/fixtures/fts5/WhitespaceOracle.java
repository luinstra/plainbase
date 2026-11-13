import java.util.regex.Pattern;

/**
 * Lists every Unicode scalar value that the FTS5 MATCH builder's token splitter, Kotlin Regex("(?U)\\s+") on the JVM,
 * treats as whitespace: one upper-case hex code point per line. Surrogate code points are skipped because a Rust
 * string cannot hold them. Regenerate from the crate root with JDK 25 (the JDK the server runs on):
 * java tests/fixtures/fts5/WhitespaceOracle.java > tests/fixtures/fts5/unicode-whitespace.txt
 */
class WhitespaceOracle {
    public static void main(String[] args) {
        var whitespace = Pattern.compile("(?U)\\s");
        for (int codePoint = 0; codePoint <= Character.MAX_CODE_POINT; codePoint++) {
            if (codePoint >= Character.MIN_SURROGATE && codePoint <= Character.MAX_SURROGATE) continue;
            if (whitespace.matcher(new String(Character.toChars(codePoint))).matches()) {
                System.out.printf("%04X%n", codePoint);
            }
        }
    }
}

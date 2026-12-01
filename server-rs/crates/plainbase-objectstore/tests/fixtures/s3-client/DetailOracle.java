import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;

// Regenerate from the worktree root with JDK 25:
// java server-rs/crates/plainbase-objectstore/tests/fixtures/s3-client/DetailOracle.java > server-rs/crates/plainbase-objectstore/tests/fixtures/s3-client/error-detail.tsv
// Mirrors the byte boundary and UTF-16 take used by the JVM server, including its UTF-8 log encoding.
class DetailOracle {
    static int completeEnd(byte[] bytes) {
        int end = bytes.length;
        if (end == 0 || (bytes[end - 1] & 0x80) == 0) return end;
        int k = 0;
        while (k < 3 && end - 1 - k >= 0 && (bytes[end - 1 - k] & 0xc0) == 0x80) k++;
        int at = end - 1 - k;
        if (at < 0) return end;
        int lead = bytes[at] & 255;
        int need;
        if ((lead & 0xe0) == 0xc0) need = 2;
        else if ((lead & 0xf0) == 0xe0) need = 3;
        else if ((lead & 0xf8) == 0xf0) need = 4;
        else return end;
        return k + 1 < need ? at : end;
    }
    static String decimal(byte[] bytes) {
        var out = new StringBuilder();
        for (byte b : bytes) { if (!out.isEmpty()) out.append(','); out.append(b & 255); }
        return out.isEmpty() ? "-" : out.toString();
    }
    static byte[] join(String prefix, int... tail) {
        byte[] head = prefix.getBytes(StandardCharsets.UTF_8);
        byte[] result = Arrays.copyOf(head, head.length + tail.length);
        for (int i = 0; i < tail.length; i++) result[head.length + i] = (byte) tail[i];
        return result;
    }
    public static void main(String[] args) {
        var cases = new ArrayList<byte[]>();
        cases.add(new byte[0]);
        cases.add(join("abc"));
        cases.add(join("", 0xc2));
        cases.add(join("", 0xe3));
        cases.add(join("", 0xe3, 0x82));
        cases.add(join("", 0xf0));
        cases.add(join("", 0xf0, 0x9f));
        cases.add(join("", 0xf0, 0x9f, 0x98));
        cases.add(join("", 0xc2, 0xa3));
        cases.add(join("", 0xe3, 0x82, 0xac));
        cases.add(join("", 0xf0, 0x9f, 0x98, 0x80));
        cases.add(join("", 0x80));
        cases.add(join("", 0x80, 0x80, 0x80, 0x80));
        cases.add(join("", 0xff));
        cases.add(join("", 0xed, 0xa0, 0x80));
        cases.add(join("", 0xed, 0xa0));
        cases.add(join("a".repeat(501)));
        cases.add(join("a".repeat(499) + "😀tail"));
        cases.add(join("a".repeat(498) + "😀tail"));
        cases.add(join("a".repeat(499) + "£tail"));
        cases.add(join("😀".repeat(250) + "tail"));
        // Three-byte characters fill the byte cap before reaching the UTF-16 display cap.
        cases.add(join("😀".repeat(2047), 0xf0, 0x9f, 0x98));
        cases.add(join("a".repeat(8191), 0xe3, 0x82, 0xac));
        cases.add(join("a".repeat(8192) + "SECRET-TAIL"));
        for (byte[] input : cases) {
            byte[] bounded = Arrays.copyOf(input, Math.min(input.length, 8192));
            int complete = completeEnd(bounded);
            String text = new String(bounded, 0, complete, StandardCharsets.UTF_8);
            String detail = text.substring(0, Math.min(text.length(), 500));
            System.out.println(decimal(input) + "\t" + complete + "\t" + decimal(detail.getBytes(StandardCharsets.UTF_8)));
        }
    }
}

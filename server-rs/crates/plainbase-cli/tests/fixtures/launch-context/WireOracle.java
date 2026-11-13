import java.nio.ByteBuffer;
import java.nio.CharBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HexFormat;

// Regenerate from this directory: java WireOracle.java inputs.tsv oracle.tsv
// Uses the JVM server's strict charset, UTF-16 scalar checks and byte framing expressions.
class WireOracle {
    static class ProtocolFrameTooLarge extends IllegalArgumentException {}

    static String text(String hex) {
        if (hex.equals("-")) return "";
        var value = new StringBuilder();
        for (int i = 0; i < hex.length(); i += 4) {
            value.append((char) Integer.parseInt(hex.substring(i, i + 4), 16));
        }
        return value.toString();
    }

    static String hex(String text) {
        if (text.isEmpty()) return "-";
        var hex = new StringBuilder();
        for (int i = 0; i < text.length(); i++) hex.append(String.format("%04x", (int) text.charAt(i)));
        return hex.toString();
    }

    static boolean safe(String text) {
        for (int i = 0; i < text.length(); i++) {
            char c = text.charAt(i);
            if (c == '\uFFFD' || Character.isLowSurrogate(c)) return false;
            if (Character.isHighSurrogate(c)) {
                if (i + 1 == text.length() || !Character.isLowSurrogate(text.charAt(i + 1))) return false;
                i++;
            }
        }
        return true;
    }

    static String result(String[] fields) throws CharacterCodingException {
        String op = fields[1];
        if (op.equals("decode")) {
            byte[] frame = fields[2].equals("-") ? new byte[0] : HexFormat.of().parseHex(fields[2]);
            var decoder = StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT).onUnmappableCharacter(CodingErrorAction.REPORT);
            return "text:" + hex(decoder.decode(ByteBuffer.wrap(frame, 0, frame.length - 1)).toString());
        }
        String text = text(fields[2]) + text(fields[3]).repeat(Integer.parseInt(fields[4]));
        if (op.equals("safe")) return Boolean.toString(safe(text));
        int limit = Integer.parseInt(fields[5]) - (op.equals("line") ? 1 : 0);
        if (limit <= 0) throw new IllegalArgumentException();
        if (text.length() > limit) throw new ProtocolFrameTooLarge();
        var encoded = StandardCharsets.UTF_8.newEncoder()
            .onMalformedInput(CodingErrorAction.REPORT).onUnmappableCharacter(CodingErrorAction.REPORT)
            .encode(CharBuffer.wrap(text));
        if (encoded.remaining() > limit) throw new ProtocolFrameTooLarge();
        return "ok:" + (encoded.remaining() + (op.equals("line") ? 1 : 0));
    }

    public static void main(String[] args) throws Exception {
        var output = new StringBuilder();
        int count = 0;
        for (String row : Files.readAllLines(Path.of(args[0]), StandardCharsets.UTF_8)) {
            String result;
            try {
                result = result(row.split("\t"));
            } catch (CharacterCodingException failure) {
                result = "CharacterCodingException";
            } catch (ProtocolFrameTooLarge failure) {
                result = "ProtocolFrameTooLarge";
            } catch (IndexOutOfBoundsException failure) {
                result = "IndexOutOfBoundsException";
            } catch (IllegalArgumentException failure) {
                result = "IllegalArgumentException";
            }
            output.append(row).append('\t').append(result).append('\n');
            count++;
        }
        if (count != 22) throw new AssertionError("expected 22 distinct cases, got " + count);
        Files.writeString(Path.of(args[1]), output, StandardCharsets.UTF_8);
        System.out.println("wrote " + count + " cases");
    }
}

import com.plainbase.frameworks.security.ApiTokenMinter;
import com.plainbase.frameworks.security.SessionTokenMinter;
import com.plainbase.frameworks.security.SetupTokenMinter;
import com.plainbase.frameworks.security.TokenHasher;
import java.security.SecureRandom;
import java.util.HexFormat;

// Run with the compiled Kotlin server and kotlin-stdlib on the classpath; stdout is token-oracle.tsv.
class TokenOracle {
    static class FixedRandom extends SecureRandom {
        private int next;

        FixedRandom(int start) { next = start; }

        @Override public void nextBytes(byte[] bytes) {
            for (int i = 0; i < bytes.length; i++) bytes[i] = (byte) next++;
        }
    }

    public static void main(String[] args) {
        var hasher = new TokenHasher();
        var hex = HexFormat.of();
        for (int start : new int[] {0, 128, 248}) {
            var api = new ApiTokenMinter(hasher, new FixedRandom(start)).mint();
            System.out.printf("api\t%d\t%s\t%s\t%s\t%n", start,
                api.getId(), api.getPlaintext(), hex.formatHex(api.getSecretHash()));
            var session = new SessionTokenMinter(hasher, new FixedRandom(start)).mint();
            System.out.printf("session\t%d\t\t%s\t%s\t%s%n", start,
                session.getPlaintext(), hex.formatHex(session.getTokenHash()), hex.formatHex(session.getCsrfToken()));
            var setup = new SetupTokenMinter(hasher, new FixedRandom(start)).mint();
            System.out.printf("setup\t%d\t\t%s\t%s\t%n", start,
                setup.getPlaintext(), hex.formatHex(setup.getTokenHash()));
        }
    }
}

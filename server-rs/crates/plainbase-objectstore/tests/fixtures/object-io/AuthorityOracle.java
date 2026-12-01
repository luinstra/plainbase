import io.ktor.http.URLBuilder;
import io.ktor.http.URLBuilderKt;
import io.ktor.http.URLParserKt;
import io.ktor.http.URLProtocolKt;
import io.ktor.http.Url;
import io.ktor.http.UrlKt;

// Run with the same cached Ktor 3.5.2 classpath as RedirectOracle.java, writing authority.tsv.
// Emulates HttpRedirect.handleCall's per-hop decisions in Ktor 3.5.2: the current call's built Url
// against the next request's URLBuilder (authority string equality, isSecure downgrade).
class AuthorityOracle {
    public static void main(String[] args) {
        String[][] cases = {
            {"https://bucket.example/a", "https://BUCKET.example/b"},
            {"http://h:443/a", "https://h/b"},
            {"https://h/a", "ftp://h/b"},
            {"http://localhost:8080/a", "http://LOCALHOST:8080/b"},
            {"http://Localhost:8080/a", "/b"},
            {"https://h.example/a", "https://h.example:443/b"},
            {"http://h.example:80/a", "http://h.example/b"},
            {"http://h.example/a", "http://h.example:80/b"},
            {"http://user@h.example/a", "http://h.example/b"},
            {"http://h.example/a", "http://h.example:8080/b"},
            {"https://h.example/a", "ftp://h.example/b"},
            {"https://h.example/a", "HTTP://h.example/b"},
            {"http://h.example/a", "https://h.example/b"},
            {"http://[::1]:8080/a", "http://[::1]:8080/b"},
            {"http://localhost:8080/a", "http://localhost:8080"},
            {"http://user:pass@h.example/a", "http://user:pass@h.example/b"},
            {"http://user:pass@h.example/a", "http://user:other@h.example/b"},
            {"http://user@h.example/a", "http://USER@h.example/b"},
            {"http://h.example/a", "ftp://h.example:21/b"},
            {"http://h.example/a", "ws://h.example:80/b"},
            {"http://h.example/a", "wss://h.example:443/b"},
            {"https://h.example:80/a", "http://h.example/b"},
        };
        for (var c : cases) {
            var cb = new URLBuilder();
            URLParserKt.takeFrom(cb, c[0]);
            Url current = cb.build();
            var next = new URLBuilder();
            URLParserKt.takeFrom(next, c[0]);
            next.getParameters().clear();
            URLParserKt.takeFrom(next, c[1]);
            boolean downgrade = URLProtocolKt.isSecure(current.getProtocol()) && !URLProtocolKt.isSecure(next.getProtocol());
            String a = UrlKt.getAuthority(current);
            String b = URLBuilderKt.getAuthority(next);
            System.out.println(c[0] + "\t" + c[1] + "\t" + next.buildString() + "\tcur=" + a + "\tnext=" + b
                + "\tremoveAuth=" + !a.equals(b) + "\tdowngradeRefused=" + downgrade);
        }
    }
}

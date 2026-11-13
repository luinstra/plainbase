import com.plainbase.domain.content.TreePath;
import com.plainbase.domain.history.Commit;
import com.plainbase.domain.history.CommitIdentity;
import com.plainbase.domain.history.FileDiff;
import com.plainbase.domain.page.Frontmatter;
import com.plainbase.domain.page.FrontmatterValue;
import com.plainbase.domain.page.PageId;
import com.plainbase.domain.page.ProposalId;
import com.plainbase.domain.repository.ProposalOperation;
import com.plainbase.domain.repository.ProposalRow;
import com.plainbase.domain.repository.ProposalStatus;
import com.plainbase.domain.repository.ProposalSummaryRow;
import com.plainbase.domain.service.ProposalSummaryView;
import com.plainbase.domain.service.ProposalView;
import com.plainbase.frameworks.ktor.dto.*;
import com.plainbase.frameworks.protocol.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import kotlin.time.Instant;
import kotlinx.serialization.KSerializer;
import kotlinx.serialization.json.JsonArray;
import kotlinx.serialization.json.JsonElement;
import kotlinx.serialization.json.JsonElementKt;
import kotlinx.serialization.json.JsonNull;
import kotlinx.serialization.json.JsonObject;

/**
 * Regenerate from the workspace root with the compiled Kotlin server and its pinned runtime:
 * set ORACLE_CP to server/build/classes/kotlin/main plus the Gradle-cache jars for kotlin-stdlib 2.4.20 and
 * kotlinx-serialization-{core,json}-jvm 1.11.0, separated by colons.
 * java -cp "$ORACLE_CP" \
 *     server-rs/crates/plainbase-protocol/tests/fixtures/response-encoding/ResponseEncodingOracle.java \
 *     server-rs/crates/plainbase-protocol/tests/fixtures/response-encoding/responses.tsv
 *
 * Columns: case name, the exact RestJson.encodeToString output. Every Kotlin default is taken through the generated
 * default constructor (a mask), never restated here, so the Rust constructors are checked against Kotlin's defaults.
 * The "map." rows run the Kotlin domain-to-DTO mapping functions first, so Kotlin's own Instant.toString renders the
 * timestamps. The Rust test builds the same values by case name and compares bytes.
 */
public class ResponseEncodingOracle {
    static final String ESC = "q\"b\\s/\b\f\n\r\t\u0000\u001f é 編 😀 \u007f ";
    static final String HASH = "sha256:" + "a".repeat(64);
    static final String ZERO_HASH = "sha256:" + "0".repeat(64);
    static final String ID1 = "01900000-0000-7000-9000-000000000001";
    static final String ID2 = "01900000-0000-7000-9000-000000000002";
    static final String PAGE = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    static final String TIME = "2026-06-01T12:00:00Z";
    static final String NATIVE_TIME = "2023-11-14T22:13:20Z";
    static final String NATIVE_DIFF = "@@ -0,0 +1,1 @@\n+x\n";

    static final List<String> rows = new ArrayList<>();

    static <T> void add(String name, KSerializer<T> serializer, T value) {
        String encoded = RestJsonKt.getRestJson().encodeToString(serializer, value);
        if (encoded.contains("\t") || encoded.contains("\n") || encoded.contains("\r")) {
            throw new IllegalStateException("row would not survive TSV: " + name);
        }
        rows.add(name + "\t" + encoded);
    }

    static JsonElement p(String value) { return JsonElementKt.JsonPrimitive(value); }

    static JsonElement p(Number value) { return JsonElementKt.JsonPrimitive(value); }

    static JsonElement p(Boolean value) { return JsonElementKt.JsonPrimitive(value); }

    static JsonObject obj(Object... pairs) {
        Map<String, JsonElement> map = new LinkedHashMap<>();
        for (int i = 0; i < pairs.length; i += 2) map.put((String) pairs[i], (JsonElement) pairs[i + 1]);
        return new JsonObject(map);
    }

    static Instant at(long seconds, int nanos) { return Instant.Companion.fromEpochSeconds(seconds, nanos); }

    /**
     * Calls the Kotlin constructor that ends in a DefaultConstructorMarker: javac cannot see these synthetic members.
     * With a mask, it is the generated default constructor (bit i set takes parameter i's Kotlin default); with null,
     * it is the bridge Kotlin emits for a constructor taking a value class.
     */
    @SuppressWarnings("unchecked")
    static <T> T kotlin(Class<T> type, Integer mask, Object... args) throws ReflectiveOperationException {
        int count = args.length + (mask == null ? 1 : 2);
        for (var constructor : type.getDeclaredConstructors()) {
            Class<?>[] params = constructor.getParameterTypes();
            if (params.length == count && params[count - 1].getName().equals("kotlin.jvm.internal.DefaultConstructorMarker")
                && (mask == null || params[count - 2] == int.class)) {
                Object[] all = java.util.Arrays.copyOf(args, count);
                if (mask != null) all[count - 2] = mask;
                constructor.setAccessible(true);
                return (T) constructor.newInstance(all);
            }
        }
        throw new IllegalStateException("no marker constructor on " + type);
    }

    static ProposalSummaryRow summaryRow(Instant createdAt, String pageId) throws ReflectiveOperationException {
        return kotlin(ProposalSummaryRow.class, null, ProposalId.Companion.require(ID1), ProposalOperation.EDIT,
            pageId == null ? null : PageId.Companion.require(pageId), TreePath.Companion.require("guides/a.md"), "docs", HASH,
            ProposalStatus.CONFLICTED, ESC, "agent", "pb_token", "ci-bot", null, null, null, createdAt, null);
    }

    static ProposalRow row(ProposalOperation operation, ProposalStatus status, Instant createdAt, Instant decidedAt,
                           String statusReason) throws ReflectiveOperationException {
        boolean decided = decidedAt != null;
        return kotlin(ProposalRow.class, null, ProposalId.Companion.require(ID2), operation,
            operation == ProposalOperation.EDIT ? PageId.Companion.require(PAGE) : null, "archive",
            operation == ProposalOperation.EDIT ? HASH : null, TreePath.Companion.require("new/page.md"), new byte[] {1, 2},
            "why", "--- a\n+++ b\n", status, "builtin", "alice", "Alice", decided ? "builtin" : null, decided ? "bob" : null,
            decided ? ESC : null, createdAt, decidedAt, decided ? "abc123" : null, statusReason);
    }

    public static void main(String[] args) throws Exception {
        // ---- discussions ---------------------------------------------------------------------------------------
        DiscussionActorDto ada = new DiscussionActorDto("human:ada", "human", "Ada");
        DiscussionItemDto full = new DiscussionItemDto(ID1, new DiscussionPageDto(PAGE, "guides/a.md", "id"), "open", "exact",
            null, new DiscussionRangeDto(3, 9),
            new DiscussionCandidatesDto(2, List.of(new DiscussionRangeDto(1, 2), new DiscussionRangeDto(-5, Integer.MAX_VALUE)), false),
            new DiscussionPlacementDto("block", "b1", 9007199254740993L), ESC, 4, ada, TIME, "2026-06-01T12:00:00.123Z", HASH);
        DiscussionItemDto sparse = kotlin(DiscussionItemDto.class, 1 << 13, ID2, new DiscussionPageDto(null, null, "orphan"), null,
            "orphaned", "anchor_missing", null, null, new DiscussionPlacementDto("page", null, null), null, 0, null, null, null, null);
        add("discussionList.full", DiscussionListDto.Companion.serializer(),
            new DiscussionListDto(List.of(full, sparse), "cursor-1", true, null));
        add("discussionList.empty", DiscussionListDto.Companion.serializer(),
            new DiscussionListDto(List.of(), null, false, "discussions_disabled"));
        DiscussionActorDto bot = new DiscussionActorDto("agent:x", "agent", "bot");
        JsonObject discussion = obj("id", p(ID1), "comment_count", p(2),
            "anchor", obj("kind", p("quote"), "line", p(-7L), "tags", new JsonArray(List.of(p("a"), JsonNull.INSTANCE, p(true), p(false)))),
            "status", JsonNull.INSTANCE, "long", p(9007199254740993L), "text", p(ESC));
        add("discussionDetail.full", DiscussionDetailDto.Companion.serializer(), new DiscussionDetailDto(discussion, List.of(
            new DiscussionCommentDto(ID1, bot, TIME, null, false, "<p>x &amp; y</p>", ESC),
            new DiscussionCommentDto(ID2, ada, TIME, "2026-06-02T00:00:00Z", true, "", "")), "c-2", true, null));
        add("discussionDetail.absent", DiscussionDetailDto.Companion.serializer(),
            new DiscussionDetailDto(null, List.of(), null, false, "unavailable"));
        add("discussionPreview", DiscussionPreviewDto.Companion.serializer(),
            new DiscussionPreviewDto(HASH, 0L, 9_999_999_999L, "sel", ESC));
        add("discussionMutation.comment", DiscussionMutationDto.Companion.serializer(), new DiscussionMutationDto(ID1, ID2, null));
        add("discussionMutation.commit", DiscussionMutationDto.Companion.serializer(), new DiscussionMutationDto(ID1, null, "abc123"));

        // ---- proposals -----------------------------------------------------------------------------------------
        add("proposeChangeResponse", ProposeChangeResponse.Companion.serializer(),
            new ProposeChangeResponse(ID1, "PENDING", "@@ -1 +1 @@\n-a\n+b\n"));
        add("listChanges", ListChangesResponse.Companion.serializer(), new ListChangesResponse(List.of(
            new ChangeSummary(ID1, "edit", "PENDING", "docs", "guides/a.md", PAGE, false, "ci-bot", TIME, ESC),
            new ChangeSummary(ID2, "create", "APPLIED", "archive", "new.md", null, true, "", TIME, ""))));
        add("changeDetail.pending", ChangeDetail.Companion.serializer(), kotlin(ChangeDetail.class, 1 << 19, ID1, "edit", "PENDING",
            "docs", "guides/a.md", PAGE, HASH, false, "ci-bot", "agent", "pb_token", TIME, "r", "diff", null, null, null, null, null,
            null));
        add("changeDetail.decided", ChangeDetail.Companion.serializer(), new ChangeDetail(ID2, "create", "FAILED", "archive",
            "new.md", null, null, true, "label", "builtin", "alice", TIME, ESC, "", "builtin", "bob", "no",
            "2026-06-02T00:00:00.000001Z", "deadbeef", "create_path_taken"));

        // ---- reads ---------------------------------------------------------------------------------------------
        add("validateLinks.broken", ValidateLinksResponse.Companion.serializer(), new ValidateLinksResponse(List.of(
            new BrokenLinkDto("guides/a.md", "./gone.md", "gone", "broken_missing"),
            new BrokenLinkDto("guides/a.md", "#nope", ESC, "broken_anchor"))));
        add("validateLinks.clean", ValidateLinksResponse.Companion.serializer(), new ValidateLinksResponse(List.of()));
        add("pageMetadata.full", PageMetadataResponse.Companion.serializer(), new PageMetadataResponse(PAGE, "docs", "guides/a.md",
            "/docs/guides/a", "/p/docs/" + PAGE, HASH, "abc123", "A",
            List.of(new HeadingDto("intro", 1, "Intro"), new HeadingDto("deep", 6, ESC))));
        add("pageMetadata.sparse", PageMetadataResponse.Companion.serializer(), new PageMetadataResponse(PAGE, "docs", "shadowed.md",
            null, "/p/docs/" + PAGE, HASH, null, "", List.of()));
        add("pageResponse.full", PageResponse.Companion.serializer(), new PageResponse(PAGE, "docs", "guides/a.md", "a",
            "/docs/guides/a", "A", "# A\n",
            obj("title", p("A"), "tags", new JsonArray(List.of(p("ops"), p("deploy"))), "empty", new JsonArray(List.of()), "esc", p(ESC)),
            HASH, true, "abc123",
            new CitationDto(PAGE, "intro", "guides/a.md", HASH, "abc123", "plainbase://docs/" + PAGE + "#intro@" + HASH)));
        add("pageResponse.sparse", PageResponse.Companion.serializer(), new PageResponse(PAGE, "docs", "shadowed.md", "shadowed",
            null, "Shadowed", "", obj(), HASH, false, null,
            new CitationDto(PAGE, null, "shadowed.md", HASH, null, "plainbase://docs/" + PAGE + "@" + HASH)));

        // ---- auth ----------------------------------------------------------------------------------------------
        add("loginResponse", LoginResponse.Companion.serializer(), new LoginResponse("abc"));
        add("sessionResponse.anonymous", SessionResponse.Companion.serializer(), new SessionResponse(false, null, null, "builtin"));
        add("sessionResponse.authenticated", SessionResponse.Companion.serializer(), new SessionResponse(true, "alice", "abc", "builtin"));
        add("createdUserResponse", CreatedUserResponse.Companion.serializer(), new CreatedUserResponse("u1", "bob", "tok"));
        add("userListResponse.one", UserListResponse.Companion.serializer(),
            new UserListResponse(List.of(new UserResponse("u1", "bob", null, false))));
        add("userListResponse.two", UserListResponse.Companion.serializer(), new UserListResponse(List.of(
            new UserResponse("u1", "bob", null, false), new UserResponse("u2", ESC, "Bob B", true))));
        add("tokenListResponse", TokenListResponse.Companion.serializer(), new TokenListResponse(List.of(
            new TokenMetaResponse("t1", "ci", "propose", TIME, null, null, null),
            new TokenMetaResponse("t2", "x", "commit", TIME, TIME, TIME, TIME))));
        add("createdTokenResponse", CreatedTokenResponse.Companion.serializer(), new CreatedTokenResponse("t1", "pb_secret"));
        add("auditListResponse", AuditListResponse.Companion.serializer(), new AuditListResponse(List.of(
            new AuditEntryResponse("a1", TIME, "human", null, null, "page.write", "guides/a.md", "allow"),
            new AuditEntryResponse("a2", TIME, "agent", "builtin", "x", "proposal", "proposal:p", "deny"))));
        add("roleListResponse", RoleListResponse.Companion.serializer(),
            new RoleListResponse(List.of(new RoleResponse("proxy", "ada@example.com", "admin", TIME))));
        // Request DTOs encoded as the Kotlin round-trip tests encode them, for the Rust decode half of those tests.
        add("request.login", LoginRequest.Companion.serializer(), new LoginRequest("alice", "pw"));
        add("request.setup", SetupConsumeRequest.Companion.serializer(), new SetupConsumeRequest("tok", "alice", "pw"));
        add("request.reset", ResetConsumeRequest.Companion.serializer(), new ResetConsumeRequest("tok", "new"));
        add("request.change", ChangePasswordRequest.Companion.serializer(), new ChangePasswordRequest("old", "new"));
        add("request.createUser", CreateUserRequest.Companion.serializer(), new CreateUserRequest("bob", "Bob", "editor"));

        // ---- history -------------------------------------------------------------------------------------------
        add("historyResponse.full", HistoryResponse.Companion.serializer(), new HistoryResponse(true, List.of(
            new CommitDto("1111", "Ada", "ada@example.com", TIME, "Bob", "bob@example.com", "2026-06-01T12:00:00.500Z", ESC))));
        add("historyResponse.off", HistoryResponse.Companion.serializer(), new HistoryResponse(false, List.of()));
        add("diffResponse", DiffResponse.Companion.serializer(), new DiffResponse(true, "1111", "2222", "guides/a.md", "--- a\n+++ b\n"));

        // ---- apply / rebase ------------------------------------------------------------------------------------
        add("applyResult.defaults", ApplyResultResponse.Companion.serializer(),
            kotlin(ApplyResultResponse.class, 0b1010, HASH, null, TIME, null));
        add("applyResult.full", ApplyResultResponse.Companion.serializer(),
            new ApplyResultResponse(HASH, "abc", TIME, List.of("reindex_deferred")));
        add("applyResult.emptyWarnings", ApplyResultResponse.Companion.serializer(), new ApplyResultResponse(HASH, null, TIME, List.of()));
        add("conflicted.defaultCode", ConflictedResponse.Companion.serializer(),
            kotlin(ConflictedResponse.class, 1, null, HASH, "a.md"));
        add("conflicted.allDefaults", ConflictedResponse.Companion.serializer(), kotlin(ConflictedResponse.class, 7, null, null, null));
        add("rebased.defaultStatus", RebasedResponse.Companion.serializer(), kotlin(RebasedResponse.class, 4, HASH, "diff\n", null));

        // ---- the exact values of the Kotlin native round-trip tests --------------------------------------------
        add("native.proposeChangeResponse", ProposeChangeResponse.Companion.serializer(),
            new ProposeChangeResponse(ID1, "PENDING", NATIVE_DIFF));
        add("native.changeDetail", ChangeDetail.Companion.serializer(), kotlin(ChangeDetail.class, 1 << 19, ID1, "edit", "PENDING",
            "docs", "a.md", PAGE, ZERO_HASH, false, "ci", "agent", "pb_a", NATIVE_TIME, "r", NATIVE_DIFF, null, null, null, null, null,
            null));
        add("native.listChanges", ListChangesResponse.Companion.serializer(), new ListChangesResponse(List.of(
            new ChangeSummary(ID1, "edit", "PENDING", "docs", "a.md", null, false, "ci", NATIVE_TIME, "r"))));
        add("native.applyResult", ApplyResultResponse.Companion.serializer(),
            new ApplyResultResponse(HASH, "abc", NATIVE_TIME, List.of("reindex_deferred")));
        add("native.conflicted", ConflictedResponse.Companion.serializer(), kotlin(ConflictedResponse.class, 1, null, HASH, "a.md"));
        add("native.rebased", RebasedResponse.Companion.serializer(), kotlin(RebasedResponse.class, 4, HASH, NATIVE_DIFF, null));
        add("native.validateLinks", ValidateLinksResponse.Companion.serializer(), new ValidateLinksResponse(List.of(
            new BrokenLinkDto("guides/a.md", "./gone.md", "gone", "broken_missing"),
            new BrokenLinkDto("guides/a.md", "#nope", "top", "broken_anchor"))));
        add("native.pageMetadata", PageMetadataResponse.Companion.serializer(), new PageMetadataResponse(PAGE, "docs", "guides/a.md",
            "/docs/guides/a", "/p/docs/" + PAGE, ZERO_HASH, null, "A", List.of(new HeadingDto("intro", 1, "Intro"))));

        // ---- Kotlin's own domain-to-DTO mappings, including Instant.toString -----------------------------------
        add("map.summary.wholeSecond", ChangeSummary.Companion.serializer(),
            ProposalDtosKt.toDto(new ProposalSummaryView(summaryRow(at(1_700_000_000L, 0), null), false)));
        add("map.summary.micros", ChangeSummary.Companion.serializer(),
            ProposalDtosKt.toDto(new ProposalSummaryView(summaryRow(at(1_700_000_000L, 123_456_000), PAGE), true)));
        add("map.detail.pending", ChangeDetail.Companion.serializer(), ProposalDtosKt.toDto(new ProposalView(
            row(ProposalOperation.EDIT, ProposalStatus.PENDING, at(1_700_000_000L, 0), null, null), false)));
        add("map.detail.decided", ChangeDetail.Companion.serializer(), ProposalDtosKt.toDto(new ProposalView(
            row(ProposalOperation.CREATE, ProposalStatus.APPLIED, at(1_700_000_000L, 500_000_000), at(1_700_000_001L, 1),
                "reindex_deferred"), true)));
        for (ProposalStatus status : ProposalStatus.values()) {
            add("map.detail.status." + status.name(), ChangeDetail.Companion.serializer(), ProposalDtosKt.toDto(new ProposalView(
                row(ProposalOperation.EDIT, status, at(-1L, 999_999_999), null, null), false)));
        }
        add("map.commit", CommitDto.Companion.serializer(), HistoryDtosKt.toDto(new Commit("1111",
            new CommitIdentity("Ada", "ada@example.com"), new CommitIdentity("Bob", ESC), at(1_700_000_000L, 120_000_000),
            at(-1L, 0), ESC)));
        FileDiff diff = new FileDiff("1111", "2222", TreePath.Companion.require("guides/a.md"), "--- a\n+++ b\n");
        add("map.diff.on", DiffResponse.Companion.serializer(), HistoryDtosKt.toDto(diff, true));
        add("map.diff.off", DiffResponse.Companion.serializer(), HistoryDtosKt.toDto(diff, false));
        Map<String, FrontmatterValue> values = new LinkedHashMap<>();
        values.put("title", new FrontmatterValue.Scalar("T"));
        values.put("id", new FrontmatterValue.Scalar(PAGE));
        values.put("tags", new FrontmatterValue.StringList(List.of("a", ESC)));
        values.put("none", new FrontmatterValue.StringList(List.of()));
        Frontmatter frontmatter = new Frontmatter(values);
        add("map.frontmatter.materialized", JsonObject.Companion.serializer(),
            com.plainbase.frameworks.protocol.RestDtosKt.toJsonObject(frontmatter, true));
        add("map.frontmatter.unmaterialized", JsonObject.Companion.serializer(),
            com.plainbase.frameworks.protocol.RestDtosKt.toJsonObject(frontmatter, false));

        List<String> lines = new ArrayList<>();
        lines.add("# Generated by ResponseEncodingOracle.java; see its header to regenerate.");
        lines.add("# case\tencoded");
        lines.addAll(rows);
        Files.write(Path.of(args[0]), lines, StandardCharsets.UTF_8);
        System.out.println(rows.size() + " cases");
    }
}

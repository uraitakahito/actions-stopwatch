$version: "2"

// actions-stopwatch の API の定義。server の骨（crates/actions-stopwatch-sdk/）と、CLI が使う呼ぶ側の crate
// （crates/actions-stopwatch-client/）を、ここから ci/gen.sh で作る。
namespace dev.actionsstopwatch

use aws.protocols#restJson1
use smithy.framework#ValidationException
use smithy.test#httpRequestTests
use smithy.test#httpResponseTests

/// GitHub Actions の run を、runner を待った時間と動いていた時間に分けて返すサーバー。
/// 受けるのは、`Host` が 127.0.0.1・localhost の要求だけ。
@restJson1
@title("actions-stopwatch")
service ActionsStopwatch {
    version: "2026-12-17"
    operations: [
        GetHealth
        PutRepo
        ListRepos
        RemoveRepo
        ListRuns
        GetRun
        ListRunTimelines
        GetCollectorState
        ListCollectorEvents
    ]
    errors: [
        Forbidden
        PayloadTooLarge
        InternalError
        Unavailable
    ]
}

// ---- 共通の形 ----

/// 時刻（RFC 3339）。GitHub の時刻は秒まで。
@timestampFormat("date-time")
timestamp DateTime

/// 次のページの印。中は読まず、前の答えの `nextToken` をそのまま渡す。
@length(min: 1, max: 512)
string NextToken

/// 1 ページの数（既定は 100）。
@range(min: 1, max: 1000)
integer MaxResults

/// repo の名: `<owner>/<name>`（GitHub の名と同じ字。大文字と小文字は分けない）。
@pattern("^[A-Za-z0-9_-]{1,39}/[A-Za-z0-9._-]{1,100}$")
string RepoName

/// GitHub の owner。
@pattern("^[A-Za-z0-9_-]{1,39}$")
string Owner

/// GitHub の repo の名（owner を除く）。
@pattern("^[A-Za-z0-9._-]{1,100}$")
string Name

/// GitHub の run の id。流し直しても変わらない。
@range(min: 1)
long RunId

// ---- 誤り ----

/// 受けない要求（`Host` が 127.0.0.1・localhost でない要求・browser の中のページからの書く要求）。どの操作の前でも効く。
@error("client")
@httpError(403)
structure Forbidden {
    @required
    message: String
}

/// 本文が上限より大きい。どの操作の前でも効く。
@error("client")
@httpError(413)
structure PayloadTooLarge {
    @required
    message: String
}

/// 名指した物が無い。
@error("client")
@httpError(404)
structure NotFound {
    @required
    message: String
}

/// server の中で失敗した。訳は server の記録に書き、答えの `message` は決まった字にする。
@error("server")
@httpError(500)
structure InternalError {
    @required
    message: String
}

/// 混んでいる・時間がかかりすぎた。少し待って送り直す。
@error("server")
@httpError(503)
@retryable
structure Unavailable {
    @required
    message: String
}

// ---- 動いているか ----

/// 動いているかと、server の今の時刻。
// 試験の例の id は、ほかの repo の定義と 1 度に build しても重ならないよう、頭に service の名を付ける。
@readonly
@http(method: "GET", uri: "/healthz")
@httpRequestTests([
    {
        id: "ActionsStopwatchGetHealthRequest"
        documentation: "本文も引数も無い"
        protocol: restJson1
        method: "GET"
        uri: "/healthz"
    }
])
@httpResponseTests([
    {
        id: "ActionsStopwatchGetHealthResponse"
        documentation: "状態・バージョン・今の時刻を返す"
        protocol: restJson1
        code: 200
        headers: { "Content-Type": "application/json" }
        body: """
            {"status":"ok","version":"0.1.0","now":"2026-12-17T00:00:00Z"}"""
        bodyMediaType: "application/json"
        params: { status: "ok", version: "0.1.0", now: 1797465600 }
    }
])
operation GetHealth {
    input := {}

    output := {
        /// いつも `ok`。
        @required
        status: String

        /// server のバージョン。
        @required
        version: String

        /// server の今の時刻。
        @required
        now: DateTime
    }
}

// ---- repo ----

/// 測る repo を足す。もう測っていれば、何も変えない。
@idempotent
@http(method: "PUT", uri: "/api/repos/{owner}/{name}", code: 200)
operation PutRepo {
    input := {
        @required
        @httpLabel
        owner: Owner

        @required
        @httpLabel
        name: Name
    }

    output := {
        @required
        repo: Repo
    }

    errors: [
        ValidationException
    ]
}

/// 記録のある repo をみな、名の順に。
@readonly
@http(method: "GET", uri: "/api/repos", code: 200)
operation ListRepos {
    output := {
        @required
        repos: RepoList
    }
}

/// 測るのをやめ、その repo の記録をみな消す（戻せない）。
@idempotent
@http(method: "DELETE", uri: "/api/repos/{owner}/{name}", code: 200)
operation RemoveRepo {
    input := {
        @required
        @httpLabel
        owner: Owner

        @required
        @httpLabel
        name: Name
    }

    output := {}

    errors: [
        NotFound
        ValidationException
    ]
}

structure Repo {
    @required
    name: RepoName

    /// 残す run の始まりの境。これより後に始まった run は、みな残す。足した時は足した時で、初めの一覧が済むと、その 1 日前に戻す。測っていない repo（`probe --save` で残しただけ）では無い。
    recordedSince: DateTime
}

list RepoList {
    member: Repo
}

// ---- run ----

/// run の試みを、始まりの新しい順に。流し直した run は、試みごとに 1 行。
@readonly
@paginated(inputToken: "nextToken", outputToken: "nextToken", pageSize: "maxResults", items: "attempts")
@http(method: "GET", uri: "/api/runs", code: 200)
operation ListRuns {
    input := {
        /// この repo の物だけ。
        @httpQuery("repo")
        repo: RepoName

        @httpQuery("maxResults")
        maxResults: MaxResults

        @httpQuery("nextToken")
        nextToken: NextToken
    }

    output := {
        @required
        attempts: RunAttemptList

        /// 続きがあれば、その印。
        nextToken: NextToken
    }

    errors: [
        NotFound
        ValidationException
    ]
}

/// run 1 つの試みをみな、番号の順に。job と step まで返す。
@readonly
@http(method: "GET", uri: "/api/runs/{runId}", code: 200)
operation GetRun {
    input := {
        @required
        @httpLabel
        runId: RunId
    }

    output := {
        @required
        attempts: RunDetailList
    }

    errors: [
        NotFound
        ValidationException
    ]
}

/// 期間（`from` 以後、`to` より前）に少しでも重なる試みを、待ちと実行の区間を付けて、始まりの順に。repo はまたぐ。
/// 終わっていない試みは、今も続いている物として重なりを見る。どこまで続いていたと分かっているかは `seenAt`。
@readonly
@paginated(inputToken: "nextToken", outputToken: "nextToken", pageSize: "maxResults", items: "timelines")
@http(method: "GET", uri: "/api/run-timelines", code: 200)
@httpResponseTests([
    {
        id: "ActionsStopwatchListRunTimelinesResponse"
        documentation: "終わった試みには区間の終わりがあり、走っている試みには終わりが無い"
        protocol: restJson1
        code: 200
        headers: { "Content-Type": "application/json" }
        body: """
            {"timelines":[
              {"repo":"octo/hello","runId":9,"attempt":2,"runNumber":7,"workflow":".github/workflows/ci.yml","event":"push",
               "branch":"main","commitTitle":"Fix","status":"completed","conclusion":"success",
               "url":"https://github.com/octo/hello/actions/runs/9",
               "startedAt":"2026-12-17T00:00:00Z","endedAt":"2026-12-17T00:01:00Z",
               "hitTimeLimit":false,"jobsKnown":true,"seenAt":"2026-12-17T00:02:00Z",
               "waiting":[{"start":"2026-12-17T00:00:00Z","end":"2026-12-17T00:00:10Z"}],
               "running":[{"start":"2026-12-17T00:00:10Z","end":"2026-12-17T00:01:00Z"}]},
              {"repo":"octo/hello","runId":10,"attempt":1,"runNumber":8,"workflow":".github/workflows/ci.yml","event":"push",
               "status":"in_progress","url":"https://github.com/octo/hello/actions/runs/10",
               "startedAt":"2026-12-17T00:00:30Z","hitTimeLimit":false,"jobsKnown":false,"seenAt":"2026-12-17T00:02:00Z",
               "waiting":[],"running":[]}
            ]}"""
        bodyMediaType: "application/json"
        params: {
            timelines: [
                {
                    repo: "octo/hello"
                    runId: 9
                    attempt: 2
                    runNumber: 7
                    workflow: ".github/workflows/ci.yml"
                    event: "push"
                    branch: "main"
                    commitTitle: "Fix"
                    status: "completed"
                    conclusion: "success"
                    url: "https://github.com/octo/hello/actions/runs/9"
                    startedAt: 1797465600
                    endedAt: 1797465660
                    hitTimeLimit: false
                    jobsKnown: true
                    seenAt: 1797465720
                    waiting: [{ start: 1797465600, end: 1797465610 }]
                    running: [{ start: 1797465610, end: 1797465660 }]
                }
                {
                    repo: "octo/hello"
                    runId: 10
                    attempt: 1
                    runNumber: 8
                    workflow: ".github/workflows/ci.yml"
                    event: "push"
                    status: "in_progress"
                    url: "https://github.com/octo/hello/actions/runs/10"
                    startedAt: 1797465630
                    hitTimeLimit: false
                    jobsKnown: false
                    seenAt: 1797465720
                    waiting: []
                    running: []
                }
            ]
        }
    }
])
operation ListRunTimelines {
    input := {
        @required
        @httpQuery("from")
        from: DateTime

        /// `from` より後。
        @required
        @httpQuery("to")
        to: DateTime

        /// この repo の物だけ。
        @httpQuery("repo")
        repo: RepoName

        @httpQuery("maxResults")
        maxResults: MaxResults

        @httpQuery("nextToken")
        nextToken: NextToken
    }

    output := {
        @required
        timelines: RunTimelineList

        /// 続きがあれば、その印。
        nextToken: NextToken
    }

    errors: [
        NotFound
        ValidationException
    ]
}

/// run の試み 1 つ。
@mixin
structure AttemptFields {
    @required
    repo: RepoName

    @required
    runId: RunId

    /// 試みの番号（1 から）。
    @required
    attempt: Integer

    /// workflow ごとの run の通し番号（GitHub の画面の `#376`）。
    @required
    runNumber: Long

    /// workflow の file（`.github/workflows/ci.yml`）。
    @required
    workflow: String

    /// run を起こした出来事（`push`・`pull_request` など）。
    @required
    event: String

    branch: String

    /// commit の文の 1 行目。
    commitTitle: String

    /// GitHub の `status`（`queued`・`in_progress`・`completed` など）。知らない語は `unknown`。
    @required
    status: String

    /// GitHub の `conclusion`（`success`・`failure`・`cancelled` など）。終わっていなければ無い。知らない語は `unknown`。
    conclusion: String

    /// GitHub の画面。
    @required
    url: String

    @required
    startedAt: DateTime

    /// 最後の job の終わり（job が無い試みでは、run が最後に変わった時）。終わっていなければ無い。
    endedAt: DateTime

    /// 時間の上限（`timeout-minutes`）で切られた job が在るか。GitHub の `conclusion` は、ただの取り消しと同じ `cancelled`。
    @required
    hitTimeLimit: Boolean

    /// 今の `status`・`conclusion` になってから、job を聞いたか。`false` の間は、区間が空か、前に聞いた時の物。
    @required
    jobsKnown: Boolean

    /// GitHub から最後に受け取った時刻。終わっていない試みは、この時刻まで続いていたと分かっている。
    @required
    seenAt: DateTime
}

/// 試みの、待ちと実行の区間。並んで動いた job の重なりは 1 つにまとめてある。
@mixin
structure SpanFields {
    /// どれかの job が runner を待っていた区間（始まりの順）。
    @required
    waiting: SpanList

    /// どれかの job が動いていた区間（始まりの順）。
    @required
    running: SpanList
}

structure Span {
    @required
    start: DateTime

    /// まだ続いていれば無い。
    end: DateTime
}

list SpanList {
    member: Span
}

structure RunAttempt with [AttemptFields] {}

list RunAttemptList {
    member: RunAttempt
}

structure RunTimeline with [AttemptFields, SpanFields] {}

list RunTimelineList {
    member: RunTimeline
}

structure RunDetail with [AttemptFields, SpanFields] {
    @required
    jobs: JobList
}

list RunDetailList {
    member: RunDetail
}

structure Job {
    @required
    id: Long

    @required
    name: String

    /// GitHub の `status`。
    @required
    status: String

    /// GitHub の `conclusion`。終わっていなければ無い。
    conclusion: String

    /// この試みより前に終わっていて、引き継がれただけの job か。
    @required
    carriedOver: Boolean

    /// 付いた runner の名。付かなかった job では無い。
    runner: String

    /// runner を待った区間。飛ばされた job・引き継がれた job・承認待ちの job では無い。
    waiting: Span

    /// 動いていた区間。動かなかった job では無い。
    running: Span

    @required
    steps: StepList
}

list JobList {
    member: Job
}

structure Step {
    /// job の中の番号（1 から）。
    @required
    number: Integer

    @required
    name: String

    /// GitHub の `status`。
    @required
    status: String

    /// GitHub の `conclusion`。終わっていなければ無い。
    conclusion: String

    /// 動いていた区間。動かなかった step では無い。
    running: Span
}

list StepList {
    member: Step
}

// ---- 収集 ----

/// 収集が今どうしているかと、repo ごとの一覧の取れ具合。
@readonly
@http(method: "GET", uri: "/api/collector", code: 200)
operation GetCollectorState {
    output := with [CollectorStanding] {
        /// 収集が最後に動いていた時刻。1 度も起きていなければ無い。
        heartbeatAt: DateTime

        /// 測っている repo を、名の順に。
        @required
        repos: RepoListingList
    }
}

/// 収集の状態の移り変わりを、新しい順に。
@readonly
@paginated(inputToken: "nextToken", outputToken: "nextToken", pageSize: "maxResults", items: "events")
@http(method: "GET", uri: "/api/collector/events", code: 200)
operation ListCollectorEvents {
    input := {
        @httpQuery("maxResults")
        maxResults: MaxResults

        @httpQuery("nextToken")
        nextToken: NextToken
    }

    output := {
        @required
        events: CollectorEventList

        /// 続きがあれば、その印。
        nextToken: NextToken
    }

    errors: [
        ValidationException
    ]
}

/// 収集の状態と、その訳。
@mixin
structure CollectorStanding {
    /// `running`・`waiting`（GitHub に聞くのを控えている）・`stopped`。
    /// `running` でも、取れていない repo はありうる（その repo だけが断られている など）。repo の `failures` も見る。
    @required
    state: String

    /// この状態になった時刻。1 度も起きていなければ無い。
    since: DateTime

    /// 待っている訳: `call_limit`（自分で決めた要求の上限）・`retry_after`・`nearly_spent`・`refused`（GitHub の上限）・
    /// `github_failing`・`unauthorized`（認証が通らない）。
    /// 止まっている訳: `signal`（止められた）・`heartbeat_lost`（合図なしに途絶えた）・`never_started`。
    reason: String

    /// `call_limit` で、いっぱいになった窓の長さ（秒）。
    windowSeconds: Long

    /// また聞く時刻。待っている時だけ。
    resumesAt: DateTime
}

structure CollectorEvent with [CollectorStanding] {}

list CollectorEventList {
    member: CollectorEvent
}

/// repo 1 つの、run の一覧の取れ具合。
structure RepoListing {
    @required
    name: RepoName

    /// 最後に取り終わった一覧の、聞き始めの時刻。
    listedAt: DateTime

    /// 次に聞く時刻。まだ 1 度も聞いていなければ無い。
    nextAt: DateTime

    /// 続けて取れなかった数。
    @required
    failures: Integer

    /// 取れなかった訳。
    error: String
}

list RepoListingList {
    member: RepoListing
}

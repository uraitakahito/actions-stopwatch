-- 試みを始まりの順に、頁で引く。並びは問いの order by と同じ（期間に重なる試み（ListRunTimelines）は前から、
-- 新しい順の一覧（ListRuns）は後ろから読む）。無いと、頁ごとに表をみな読み、並べ直す。
create index attempts_started on attempts(started_at, run_id, number);

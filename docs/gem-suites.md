# Test suites of gems on lobzique

`mise run test:gems` takes gems that depend on `nokogiri`, puts `lobzique-nokogiri` in its
place, and runs the tests of each gem. The `Suites of gems` workflow does the same on
Linux. It starts only by hand: `gh workflow run gem-suites.yml`.

The gems come from the
[reverse dependencies of nokogiri](https://rubygems.org/gems/nokogiri/reverse_dependencies),
in the order of their downloads, and some XML gems that are further down. The list is
in [`script/gems/suites.yml`](../script/gems/suites.yml). The gems that we looked at and
do not run are in the same file, each with a reason.

## How it works

Each suite runs two times with the same gem versions: on Nokogiri (the baseline) and on
the facade. Only the tests that fail on the facade and pass on Nokogiri count. Many suites
have tests that fail on both, because they are old or need a service.

The run fails if:

- a test fails on the facade only, and is not in `known`
- a test in `known` does not fail on the facade only. Remove it from the list
- a suite does not finish, or the two runs have different numbers of tests
- a process of the suite loads the wrong Nokogiri, or none does

Logs and the names of failing tests are in `tmp/gems/out/<gem>/`. In the workflow,
they are an artifact of the failed job.

Gem versions are in `script/gems/locks/`, and each checkout has a fixed commit. So a new
release of another gem cannot make a run fail. The locks must work on macOS and Linux: if
a gem is in the bundle on only one of them, set it to `false` in `gems`.

## Commands

```sh
mise run test:gems                # all gems
mise run test:gems nori roo       # only these
mise run test:gems --lock nori    # resolve the newest versions of its dependencies first
```

Run with `--lock` after you change `ref` or `gems` of a suite, and for all gems when
`Gemfile.lock` has a new Nokogiri.

## Add a gem

Add an entry to `suites.yml` (the comment there lists the keys) and run
`mise run test:gems --lock <gem>`. If a test fails only on the facade:

- if [departures.md](departures.md) or the [facade's README](../facade/README.md) describes
  the difference, add the test to `known` with the reason
- if not, it is a bug. Open an issue, and add the test to `known` with a link to it

If the tests need a browser, a network service or an account, add the gem to `not_run`.

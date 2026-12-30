# Changelog

Notable changes in each release of mizan-dag. Versions follow [Semantic Versioning](https://semver.org/).

## 0.1.0

First tagged release.

- Reads a list of tasks from a JSON file and turns it into a schedule where no two parallel agents write the same file.
- Tasks that conflict go to one worker, or run one after the other when joining them would break a dependency.
- Tasks that only read a file can run together after the task that writes it.
- Shows what each unit waits for, and how long the schedule takes wave by wave or with each unit starting as soon as it can.
- Compares the plan with one agent doing all the work. The token savings come from fixed assumptions, not from real bills.
- Unknown dependencies, repeated ids, cycles and malformed JSON are errors, never a verdict.
- `--runs` sets the number of simulated runs, and `--log` writes a log file.

If you built an earlier commit: some plans that used to be accepted, such as plans with unknown dependencies, are now rejected. Many valid plans that used to be rejected as cycles now work.

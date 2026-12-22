"""Fail-closed official release eligibility from trusted GitHub run/job/check APIs."""
import os
import re
import sys

from publish_release import GitHub, RunIdentity

CAPACITY_FAILURE = "The job was not acquired by Runner of type hosted even after multiple attempts"
CAPACITY_NOTICE = "Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer queue times."
REQUIRED = {
    "third_party_licenses": "ubuntu-24.04",
    "desktop (windows-latest)": "windows-latest",
    "desktop (ubuntu-24.04)": "ubuntu-24.04",
    "desktop (macos-15)": "macos-15",
}
DOWNSTREAM = {"release_eligibility", "minisign_release", "release"}
MAC = "desktop (macos-15)"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def eligibility(run, jobs, identity, repository, annotations, *, legacy):
    require(
        run.get("id") == int(identity.run_id)
        and run.get("head_sha") == identity.commit
        and run.get("head_branch") == identity.tag
        and run.get("event") == "push"
        and run.get("path") == ".github/workflows/desktop.yml"
        and run.get("name") == "Desktop checks"
        and run.get("status") == "in_progress"
        and run.get("conclusion") is None
        and run.get("run_attempt") == identity.attempt
        and run.get("repository", {}).get("full_name") == repository
        and run.get("head_repository", {}).get("full_name") == repository,
        "Official tag workflow does not match live run identity",
    )
    seen = {}
    ids = set()
    for job in jobs:
        name = job.get("name")
        job_id = job.get("id")
        attempt = job.get("run_attempt")
        require(name in REQUIRED or name in DOWNSTREAM, "Unexpected release workflow job")
        require(name not in seen and type(job_id) is int and job_id > 0 and job_id not in ids,
                "Ambiguous release workflow job")
        require(job.get("run_id") == int(identity.run_id) and job.get("head_sha") == identity.commit
                and type(attempt) is int and 1 <= attempt <= identity.attempt
                and job.get("check_run_url") == f"https://api.github.com/repos/{repository}/check-runs/{job_id}",
                "Unexpected job identity or attempt")
        seen[name] = job
        ids.add(job_id)
    require(set(REQUIRED) <= seen.keys(), "Required matrix job missing")
    for name, label in REQUIRED.items():
        job = seen[name]
        require(job.get("labels") == [label] and job.get("status") == "completed",
                "Required matrix job is not complete or has unexpected runner label")
        if job.get("conclusion") == "success":
            require(type(job.get("runner_id")) is int and job["runner_id"] > 0
                    and isinstance(job.get("steps"), list) and len(job["steps"]) > 0,
                    "Successful matrix job has no execution evidence")
        else:
            require(name == MAC and not legacy and job.get("conclusion") == "cancelled"
                    and job.get("steps") == [] and job.get("runner_id") == 0
                    and job.get("runner_name") == "", "Required matrix job failed")
    mac = seen[MAC]
    if mac["conclusion"] == "success":
        return "all"
    notes = annotations(mac)
    expected = {("failure", CAPACITY_FAILURE), ("notice", CAPACITY_NOTICE)}
    require(isinstance(notes, list) and len(notes) == 2
            and all(n.get("path") == ".github" for n in notes)
            and {(n.get("annotation_level"), n.get("message")) for n in notes} == expected,
            "Mac cancellation is not an unambiguous official hosted-runner capacity failure")
    return "win-linux-capacity"


def get_jobs(api, identity):
    result = []
    total = None
    for page in range(1, 101):
        data = api.request(f"actions/runs/{identity.run_id}/jobs?filter=latest&per_page=100&page={page}")
        if total is None:
            total = data["total_count"]
        require(type(total) is int and 0 <= total <= 10000 and data["total_count"] == total,
                "Job listing changed during pagination")
        jobs = data["jobs"]
        require(isinstance(jobs, list), "Invalid jobs response")
        result.extend(jobs)
        if len(jobs) < 100:
            require(len(result) == total, "Incomplete job listing")
            return result
    raise ValueError("Job listing exceeds pagination limit")


def main():
    identity = RunIdentity.from_env()
    repository = os.environ["GITHUB_REPOSITORY"]
    legacy = os.environ["JANUS_LEGACY_UNSIGNED_RELEASE"]
    require(os.environ["GITHUB_EVENT_NAME"] == "push" and os.environ["GITHUB_REF_TYPE"] == "tag"
            and identity.tag and legacy in {"true", "false"}
            and re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository),
            "Expected official release gate")
    api = GitHub(repository, os.environ["GH_TOKEN"])
    run = api.request(f"actions/runs/{identity.run_id}")
    jobs = get_jobs(api, identity)
    result = eligibility(run, jobs, identity, repository,
                         lambda job: list(api.collection(f"check-runs/{job['id']}/annotations")),
                         legacy=legacy == "true")
    # The Actions cancellation guard is also checked by both downstream jobs.
    # Re-read the authoritative run so an intervening user cancellation blocks.
    fresh = api.request(f"actions/runs/{identity.run_id}")
    for field in ("id", "head_sha", "head_branch", "event", "path", "name", "status",
                  "conclusion", "run_attempt"):
        require(fresh.get(field) == run.get(field), "Run changed during release eligibility inspection")
    for field in ("repository", "head_repository"):
        require(fresh.get(field, {}).get("full_name") == repository,
                "Run repository changed during release eligibility inspection")
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf8") as output:
        print(f"platforms={result}", file=output)
    print(f"Verified release platform set: {result}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError, OSError) as error:
        raise SystemExit(f"Release eligibility stopped: {error}") from None

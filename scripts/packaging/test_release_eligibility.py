import unittest
from copy import deepcopy

from publish_release import RunIdentity
from release_eligibility import eligibility, get_jobs, CAPACITY_FAILURE, CAPACITY_NOTICE

IDENTITY = RunIdentity("77", "1"*40, "2"*40, 2, "v0.4.1", True)
REPO = "XiaoPb/janus"

def run():
    return dict(id=77, head_sha=IDENTITY.commit, head_branch=IDENTITY.tag,
                event="push", path=".github/workflows/desktop.yml", name="Desktop checks",
                status="in_progress", conclusion=None, run_attempt=2,
                repository={"full_name": REPO}, head_repository={"full_name": REPO})

def jobs():
    return [dict(id=i, name=name, run_id=77, head_sha=IDENTITY.commit, run_attempt=attempt,
                 status="completed", conclusion="success", steps=[{"name":"Complete job","status":"completed"}],
                 runner_id=1000, runner_name="GitHub Actions", labels=[label],
                 check_run_url=f"https://api.github.com/repos/{REPO}/check-runs/{i}")
            for i, name, label, attempt in [
               (1,"third_party_licenses","ubuntu-24.04",1),
               (2,"desktop (windows-latest)","windows-latest",1),
               (3,"desktop (ubuntu-24.04)","ubuntu-24.04",1),
               (4,"desktop (macos-15)","macos-15",2)]]

def capacity(j):
    j.update(conclusion="cancelled", steps=[], runner_id=0, runner_name="")
    return [{"path":".github","annotation_level":"failure","message":CAPACITY_FAILURE},
            {"path":".github","annotation_level":"notice","message":CAPACITY_NOTICE}]

class EligibilityTests(unittest.TestCase):
    def check(self, r, js, annotations, *, legacy=False):
        return eligibility(r, js, IDENTITY, REPO, lambda job:annotations, legacy=legacy)

    def test_all_and_mixed_attempt(self):
        self.assertEqual(self.check(run(),jobs(),[]),"all")

    def test_unallocated_capacity_and_only_that(self):
        js=jobs()
        a=capacity(js[-1])
        self.assertEqual(self.check(run(),js,a),"win-linux-capacity")
        with self.assertRaises(ValueError):
            self.check(run(),js,a,legacy=True)

    def test_user_cancel_and_ambiguous_annotations(self):
        js=jobs()
        a=capacity(js[-1])
        for annotations in [
            a[1:], a[:1], a+[dict(a[0], message="The run was canceled by @XiaoPb.")],
            [dict(a[0],message="The run was canceled by @XiaoPb."), a[1]],
            [dict(a[0],annotation_level="warning"),a[1]], a+a]:
            with self.subTest(annotations=annotations), self.assertRaises(ValueError):
                self.check(run(),js,annotations)

    def test_started_runner_or_real_failure_blocks(self):
        for substitute in [
            {"runner_id":1000}, {"runner_name":"GitHub Actions"}, {"steps":[{"name":"Compile"}]},
            {"conclusion":"failure"}, {"conclusion":"timed_out"}, {"labels":["macos-latest"]},
            {"run_attempt":3}, {"head_sha":"3"*40}, {"run_id":78}]:
            js=jobs()
            a=capacity(js[-1])
            js[-1].update(substitute)
            with self.subTest(substitute=substitute), self.assertRaises(ValueError):
                self.check(run(),js,a)

    def test_latest_api_listing_paginates_and_fails_closed_on_partial_data(self):
        class Api:
            def __init__(self, pages):
                self.pages = iter(pages)
                self.paths = []

            def request(self, path):
                self.paths.append(path)
                return next(self.pages)
        first = [{"id": i} for i in range(100)]
        last = [{"id":100}]
        api = Api([{"total_count":101, "jobs":first}, {"total_count":101, "jobs":last}])
        self.assertEqual(len(get_jobs(api, IDENTITY)), 101)
        self.assertEqual(api.paths, [
            "actions/runs/77/jobs?filter=latest&per_page=100&page=1",
            "actions/runs/77/jobs?filter=latest&per_page=100&page=2"])
        for pages in [
            [{"total_count":2,"jobs":last}],
            [{"total_count":101,"jobs":first},{"total_count":102,"jobs":last}],
        ]:
            with self.assertRaises(ValueError):
                get_jobs(Api(pages), IDENTITY)

    def test_wrong_run_or_missing_or_failed_required_job_blocks(self):
        for substitute in [
            {"conclusion":"cancelled"}, {"status":"completed"}, {"head_sha":"3"*40},
            {"head_branch":"v9.9.9"}, {"run_attempt":3}, {"event":"workflow_dispatch"}]:
            r=run()
            r.update(substitute)
            with self.subTest(substitute=substitute), self.assertRaises(ValueError):
                self.check(r,jobs(),[])
        js=jobs()
        a=capacity(js[-1])
        for invalid in [js[:-1], js+[deepcopy(js[-1])], js+[dict(js[1], name="unexpected")],
                        [js[0], dict(js[1],conclusion="failure"), *js[2:]]]:
            with self.assertRaises(ValueError):
                self.check(run(),invalid,a)

if __name__ == "__main__":
    unittest.main()

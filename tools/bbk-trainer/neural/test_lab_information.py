import unittest

from labs_scenarios import Candidate, DOMAINS, STOP, WAIT, generate_scenarios
from lab_information import conditional_peer, entropy, fit_forecast, peer_gain


def candidate(action, group=0, pending=.2, remaining=.6):
    f = [0.0] * 16
    f[11:14] = [remaining, 1-remaining, pending]
    f[14:16] = [float(action == WAIT), float(action == STOP)]
    return Candidate(action, tuple(f), group, int(action != STOP))


class ForecastTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.train = [s for d in DOMAINS for s in generate_scenarios(d, "train", 8, 1930)]
        cls.model, cls.report = fit_forecast(cls.train)

    def test_entropy_and_conditioning(self):
        self.assertEqual(entropy(0), 0)
        self.assertEqual(entropy(1), 0)
        self.assertEqual(entropy(.5), 1)
        for p in (.001, .2, .5, .9, .999):
            for q in (.05, .3, .8, .95):
                for rho in (-.9, 0, .9):
                    yes, no = conditional_peer(p, q, rho)
                    self.assertGreaterEqual(yes, 0)
                    self.assertLessEqual(yes, 1)
                    self.assertGreaterEqual(no, 0)
                    self.assertLessEqual(no, 1)
                    self.assertAlmostEqual(p*yes+(1-p)*no, q, places=9)
                    self.assertGreaterEqual(peer_gain(p,q,rho), 0)
                    self.assertLessEqual(peer_gain(p,q,rho), entropy(q)+1e-10)
        self.assertAlmostEqual(peer_gain(.4,.5,0), 0)
        self.assertGreater(peer_gain(.4,.5,.7), 0)

    def test_train_only(self):
        with self.assertRaisesRegex(ValueError, "train-only"):
            fit_forecast([*self.train, generate_scenarios("kingdoms","heldout",1)[0]])
        with self.assertRaises(ValueError):
            fit_forecast([])
        self.assertEqual(fit_forecast(self.train)[1], self.report)

    def test_visible_graph_and_wait_share_clock(self):
        cs = [candidate(0), candidate(1), candidate(2, 1),
              candidate(WAIT, -1), candidate(STOP,-1)]
        p = {0:.5,1:.5,2:.5}
        r = self.model.score("infil", cs, [], p)
        self.assertEqual(set(r), {0,1,2,WAIT,STOP})
        self.assertEqual(r[2]["peer_information_gain"], 0)
        self.assertGreaterEqual(r[0]["peer_information_gain"], 0)
        self.assertEqual(r[0]["information_gain"], 1+r[0]["peer_information_gain"])
        self.assertEqual(r[WAIT]["information_gain"], 0)
        self.assertGreaterEqual(r[WAIT]["arrival_opportunity"], 0)
        for a in (0,1,2,WAIT):
            self.assertEqual(r[a]["arrival_opportunity"], r[WAIT]["arrival_opportunity"])
            self.assertGreaterEqual(r[a]["expected_next"], 0)
            self.assertLessEqual(r[a]["expected_next"], 1)
        self.assertTrue(all(v == 0 for v in r[STOP].values()))
        # Public topology ablation: disconnect candidate 1, which leaves
        # candidate 0 with no linked peers.
        r2 = self.model.score("infil",[cs[0],candidate(1,2),*cs[2:]],[],p)
        self.assertEqual(r2[0]["peer_information_gain"], 0)
        self.assertLessEqual(r2[0]["information_gain"],r[0]["information_gain"])

    def test_final_action_and_bad_input(self):
        cs = [candidate(0,remaining=.2),candidate(WAIT,-1,remaining=.2),
              candidate(STOP,-1,remaining=.2)]
        r = self.model.score("infil",cs,[],{0:.7})
        self.assertTrue(all(v["expected_next"]==0 for v in r.values()))
        self.assertTrue(all(v["arrival_opportunity"]==0 for v in r.values()))
        with self.assertRaises(ValueError):
            self.model.score("infil",cs,[],{0:.7,1:.2})
        with self.assertRaises(ValueError):
            self.model.score("infil",cs,[],{0:float("nan")})

    def test_heldout_rollouts_using_public_probabilities(self):
        for domain in DOMAINS:
            for scenario in generate_scenarios(domain,"heldout",2,901):
                episode = scenario.new_episode()
                history = []
                while not episode.done:
                    cs = episode.observe()
                    probs = {c.action_id:c.features[0] for c in cs
                             if c.action_id not in (STOP,WAIT)}
                    result = self.model.score(domain,cs,history,probs)
                    action = max(result,key=lambda a:result[a]["information_gain"]+.25*result[a]["expected_next"])
                    outcome = episode.step(action)
                    history.append((action,outcome.hit))
                self.assertLessEqual(episode.metrics()["actions"],scenario.budget)


if __name__ == "__main__":
    unittest.main()

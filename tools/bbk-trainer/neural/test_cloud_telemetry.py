"""Decision projection is optional, bounded and independent of game state."""
import json
from types import SimpleNamespace
from unittest import TestCase
from unittest.mock import Mock, patch

import cloud_telemetry as cloud


class CloudTest(TestCase):
    def setUp(self):
        self.sender = Mock()
        self.rows = [SimpleNamespace(action_id=i, secret="private") for i in (4, 7, 10, -1)]
        self.enterContext(patch.multiple(cloud, _SOCKET=self.sender, _ADDRESS="local", _WORKSPACE="test"))
        self.enterContext(patch.object(cloud.sys, "platform", "linux"))

    def packet(self):
        packet, target = self.sender.sendto.call_args.args
        self.assertEqual(target, "local")
        self.assertEqual(packet[0], 2)
        self.assertLessEqual(len(packet), 384)
        self.assertNotIn(b"private", packet)
        return json.loads(packet[9:])

    def test_reversal_and_tied_initial(self):
        for domain, label in (("kingdoms", "Kingdoms"), ("infil", "Infiltration")):
            cloud.lab(domain, self.rows, 7, {4: .7, 7: .8}, prior={4: 1., 7: .4}, basis="CueFusion")
            data = self.packet()
            self.assertEqual((data["mode"], data["initial"], data["winner"]), (label, 0, 1))
            self.assertEqual(data["before"], [1., .4])
            self.assertEqual(data["after"], [.7, .8])
            cloud.lab(domain, self.rows, 7, {4: .7, 7: .8}, prior={4: .5, 7: .5}, basis="CueFusion")
            self.assertIsNone(self.packet()["initial"])

    def test_separate_gate_has_no_comparable_ranking(self):
        cloud.lab("infil", self.rows, 10, {4: .3, 7: .4}, basis="Threshold")
        self.assertEqual(self.packet()["options"], ["Wait", "Probe"])
        self.assertIsNone(self.packet()["after"])
        self.assertIsNone(self.packet()["initial"])

    def test_invalid_disabled_single_and_unavailable(self):
        with patch.object(cloud, "_WORKSPACE", ""):
            cloud.lab("infil", self.rows, 4, {4: .8, 7: .2})
        cloud.lab("infil", self.rows, 4, {4: .8})
        cloud.lab("infil", self.rows, 4, {4: float("nan"), 7: .2})
        cloud.lab("private", self.rows, 4, {4: .8, 7: .2})
        self.assertIsNone(cloud.address("../private"))
        self.sender.sendto.assert_not_called()
        self.sender.sendto.side_effect = BlockingIOError()
        cloud.lab("infil", self.rows, 4, {4: .8, 7: .2})
        self.sender.sendto.assert_called_once()

# SPDX-License-Identifier: FSL-1.1-Apache-2.0
"""Accepted notifier baseline guard facade (WI-753): ONE composition.

Thin public surface over the four accepted siblings (WI-745 paths, WI-751
protocol, WI-756 inventory via the mirror, WI-757 mirror). This module owns
no policy of its own: it loads each trusted sibling exactly ONCE through an
importlib spec anchored at this file (never sys.path, never a caller-chosen
path, no global module-cache entries, no environment, tool, Git, compiler
or filesystem probes at import), constructs ONE MetadataProtocol on the
paths module's single Blocked class and ONE TrackedMirror that reuses the
inventory the mirror sibling already loaded once, then binds the accepted
APIs exactly:

- Blocked plus the five path functions come from the ONE paths instance;
- parse_ls_files / exact_version / EXACT_VERSION come from the ONE
  protocol instance and its module constant;
- inventory / inventory_hash / make_mirror come from the ONE mirror.

Snapshot fields, mask and code-value semantics stay the accepted ones,
unchanged, and every refusal is the ONE shared paths.Blocked class. No CLI,
no Git discovery, no subprocess, no validation/read/write/hash/version
duplication: every runtime file operation stays delegated to the accepted
modules and the facade adds no extra branch, classifier or heuristic.
"""

import importlib.util
import os

__all__ = ["Blocked", "checked_path", "work_paths", "claim_work",
           "verify_claim", "publish_report", "parse_ls_files", "inventory",
           "inventory_hash", "make_mirror", "exact_version", "EXACT_VERSION"]


def _sibling(name: str):
    """Load one accepted sibling module once, anchored at this file."""
    location = os.path.join(os.path.dirname(os.path.abspath(__file__)),
                            name + ".py")
    spec = importlib.util.spec_from_file_location(name, location)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


_paths = _sibling("notifier_baseline_paths")
_protocol_module = _sibling("notifier_baseline_protocol")
_mirror_module = _sibling("notifier_baseline_mirror")

_protocol = _protocol_module.MetadataProtocol(_paths.Blocked)
_mirror = _mirror_module.TrackedMirror(_paths, _protocol)

Blocked = _paths.Blocked
checked_path = _paths.checked_path
work_paths = _paths.work_paths
claim_work = _paths.claim_work
verify_claim = _paths.verify_claim
publish_report = _paths.publish_report
parse_ls_files = _protocol.parse_ls_files
exact_version = _protocol.exact_version
EXACT_VERSION = _protocol_module.EXACT_VERSION
inventory = _mirror.inventory
inventory_hash = _mirror.inventory_hash
make_mirror = _mirror.make_mirror

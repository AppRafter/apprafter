// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The CLI's classified read why, as one honest phrase — no reclassification, no
// invention. Shared by the status page and the bundle-overview table (WI-1161), both of
// which word refusals with the typed answer's own classification.
import type { KubeErrorKind } from '../../../ipc/generated/KubeErrorKind';

export function kubeWords(kind: KubeErrorKind): string {
  switch (kind) {
    case 'unreachable':
      return 'the cluster did not answer';
    case 'unauthorized':
      return 'the credentials were refused';
    case 'forbidden':
      return 'the account may not read it';
    case 'kind_not_served':
      return 'the API does not serve this kind';
    case 'object_not_found':
      return 'the object is not there';
    case 'other':
      return 'the read failed';
    default: {
      // Exhaustive over the generated union: a new kind fails to compile, never quietly
      // renders as a known one.
      const rest: never = kind;
      return rest;
    }
  }
}

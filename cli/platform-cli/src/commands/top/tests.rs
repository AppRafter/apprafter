// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The fetch layer's own rule (D.5-e moved the facts to the core and the words to
//! `render::top`): a kubectl diagnostic is reduced to the sentence that names the problem.

use super::*;

#[test]
fn a_kubectl_diagnostic_is_reduced_to_the_sentence_that_names_the_problem() {
    assert_eq!(
        first_line("\nError from server (NotFound): the server could not find the requested resource\nUsage:\n  kubectl get\n"),
        "Error from server (NotFound): the server could not find the requested resource"
    );
    assert_eq!(first_line("   \n\n"), "kubectl failed without a message");
}

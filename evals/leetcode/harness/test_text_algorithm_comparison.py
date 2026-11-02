"""WZAUDIT: text wire, original promises and output-relation controls."""

import unittest
import copy
import io
import json
from pathlib import Path
import tempfile
from unittest.mock import patch

import compare_arrays as comparison
import text_algorithm_oracles as oracle
from retained import needs_retained


class ScalarWireTests(unittest.TestCase):
    def test_counted_strings_preserve_empty_space_and_scalar_units(self):
        strings = ["", " a ", "\U0001f642", "e\u0301", "\x00", "\U0010ffff"]
        self.assertEqual(oracle.decode_input(oracle.encode_strings(strings)), strings)
        self.assertEqual(oracle.expected(3, ["e\u0301"], 0), 2)
        self.assertEqual(oracle.expected(3, ["\U0001f642a\U0001f642"], 0), 2)

    def test_invalid_scalars_are_refused(self):
        for value in (-1, 0xD800, 0xDFFF, 0x110000, True):
            with self.subTest(value=value), self.assertRaises(ValueError):
                oracle.decode_input([1, 1, value])

    def test_missing_negative_overlong_and_trailing_counts_are_refused(self):
        for values in ([], [-1], [True], [1], [1, -1], [1, 2, 65], [1, 0, 65], [0, 65]):
            with self.subTest(values=values), self.assertRaises(ValueError):
                oracle.decode_input(values)

    def test_nonascii_lc3_is_admitted_but_named_ascii_domains_are_refused(self):
        oracle.validate_input(3, oracle.encode_strings(["$\u20ac\U0001f642 "]), 0)
        with self.assertRaises(ValueError):
            oracle.validate_input(125, oracle.encode_strings(["\u20ac"]), 0)

    def test_unused_parameter_and_wrong_string_cardinality_are_refused(self):
        for strings, parameter in ((["abc"], 1), ([], 0), (["a", "b"], 0)):
            with self.assertRaises(ValueError):
                oracle.validate_input(3, oracle.encode_strings(strings), parameter)


class OutputRelationTests(unittest.TestCase):
    def check(self, problem, strings, result, parameter=0):
        oracle.validate_output(problem, oracle.encode_strings(strings), parameter, result)

    def string_result(self, text):
        return [len(text), *map(ord, text)]

    def test_palindrome_accepts_alternative_optimal_tie(self):
        self.check(5, ["babad"], self.string_result("bab"))
        self.check(5, ["babad"], self.string_result("aba"))
        for wrong in ("a", "bad", "dad"):
            with self.assertRaises(ValueError):
                self.check(5, ["babad"], self.string_result(wrong))

    def test_minimum_window_uses_content_uniqueness_and_multiplicity(self):
        values = oracle.encode_strings(["aba", "a"])
        oracle.validate_input(76, values, 0)
        self.check(76, ["aba", "a"], self.string_result("a"))
        self.check(76, ["aaab", "aab"], self.string_result("aab"))
        with self.assertRaises(ValueError):
            self.check(76, ["aaab", "aab"], self.string_result("ab"))
        with self.assertRaises(ValueError):
            oracle.validate_input(76, oracle.encode_strings(["aba", "ab"]), 0)

    def test_none_window_is_empty_string_not_missing_row(self):
        self.check(76, ["a", "b"], [0])
        with self.assertRaises(ValueError):
            self.check(76, ["a", "b"], [])

    def test_anagram_groups_preserve_duplicates_and_allow_reordering(self):
        strings = ["ab", "ba", "ab", "x"]
        valid = [2, *oracle.encode_strings(["x"]), *oracle.encode_strings(["ba", "ab", "ab"])]
        self.check(49, strings, valid)
        for wrong in ([2, *oracle.encode_strings(["ab", "ba"]), *oracle.encode_strings(["x"])],
                      [1, *oracle.encode_strings(strings)],
                      [3, *oracle.encode_strings(["ab", "ab"]), *oracle.encode_strings(["ba"]), *oracle.encode_strings(["x"])]):
            with self.assertRaises(ValueError):
                self.check(49, strings, wrong)

    def test_complete_generated_sets_refuse_duplicate_or_missing_words(self):
        words = sorted(oracle.expected(17, ["23"], 0))
        self.check(17, ["23"], oracle.encode_strings(words[::-1]))
        for wrong in (words[:-1], words + words[:1]):
            with self.assertRaises(ValueError):
                self.check(17, ["23"], oracle.encode_strings(wrong))
        self.check(22, [], oracle.encode_strings(sorted(oracle.parentheses(3))), 3)

    def test_boolean_and_scalar_rows_are_exact(self):
        self.check(20, ["()"], [1])
        for wrong in ([2], [True], [], [1, 0], None):
            with self.assertRaises(ValueError):
                self.check(20, ["()"], wrong)

    def test_trailing_string_or_nested_values_are_refused(self):
        for problem, strings, output in ((43, ["2", "3"], [1, 54, 0]),
                                          (17, ["2"], [3, 1, 97, 1, 98, 1, 99, 0])):
            with self.assertRaises(ValueError):
                self.check(problem, strings, output)


class OriginalPromiseTests(unittest.TestCase):
    def test_decode_final_promise_admits_huge_dead_prefix_and_suffix_counts(self):
        for text in ("0" + "1" * 99, "1" * 98 + "00"):
            oracle.validate_input(91, oracle.encode_strings([text]), 0)
            self.assertEqual(oracle.expected(91, [text], 0), 0)
        text = "1" * 44 + "3" + "7" * 55
        self.assertEqual(len(text), 100)
        oracle.validate_input(91, oracle.encode_strings([text]), 0)
        self.assertEqual(oracle.expected(91, [text], 0), 1836311903)
        with self.assertRaises(ValueError):
            oracle.validate_input(91, oracle.encode_strings(["1" * 100]), 0)

    def test_rpn_signed_division_and_operator_order(self):
        for tokens, expected in ((["7", "-3", "/"], -2), (["-7", "3", "/"], -2),
                                 (["-7", "-3", "/"], 2), (["2", "5", "-"], -3)):
            self.assertEqual(oracle.rpn_value(tokens), expected)
            with self.assertRaises(ValueError):
                self.check_wrong_rpn(tokens, expected + 1)

    def check_wrong_rpn(self, tokens, output):
        oracle.validate_output(150, oracle.encode_strings(tokens), 0, [output])

    def test_rpn_attainable_maximum_is9999_tokens(self):
        tokens = ["0"] * 5000 + ["+"] * 4999
        self.assertEqual(len(tokens), 9999)
        oracle.validate_input(150, oracle.encode_strings(tokens), 0)
        self.assertEqual(oracle.rpn_value(tokens), 0)
        with self.assertRaises(ValueError):
            oracle.validate_input(150, oracle.encode_strings(tokens + ["0"]), 0)

    def test_rpn_invalid_grammar_divisor_and_operands_are_refused(self):
        for tokens in (["+"], ["1", "0", "/"], ["201"], ["1", "2"], ["q"]):
            with self.assertRaises(ValueError):
                oracle.validate_input(150, oracle.encode_strings(tokens), 0)

    def test_rpn_integer_text_has_no_invented_canonical_spelling_rule(self):
        for token, value in (("+001", 1), ("0001", 1), ("-000", 0), ("0" * 6000 + "1", 1)):
            oracle.validate_input(150, oracle.encode_strings([token]), 0)
            self.assertEqual(oracle.expected(150, [token], 0), value)
        for token in ("+", "", "1_0", " 1", "201", "-201"):
            with self.assertRaises(ValueError):
                oracle.decimal_operand(token)

    def test_phone_empty_is_extension_and_full_four_digit_result_has256_words(self):
        with self.assertRaises(ValueError):
            oracle.validate_input(17, oracle.encode_strings([""]), 0)
        oracle.validate_input(17, oracle.encode_strings([""]), 0, original=False)
        self.assertEqual(len(oracle.expected(17, ["7777"], 0)), 256)
        self.assertEqual(len(oracle.parentheses(8)), 1430)

    def test_multiply_leading_zero_and_dictionary_duplicates_are_refused(self):
        for problem, strings in ((43, ["00", "2"]), (139, ["a", "a", "a"])):
            with self.assertRaises(ValueError):
                oracle.validate_input(problem, oracle.encode_strings(strings), 0)


class RunnerTextBoundaryTests(unittest.TestCase):
    def test_native_input_drift_is_refused_at_final_completion(self):
        selected = [{"name": "native", "problem": 3, "numbers": oracle.encode_strings(["a"]),
                     "parameter": 0, "domain": "original", "analytic": None, "native_diagnostic": True}]
        contract = {"denominator": 150, "problems": [{"id": 3, "directory": "example",
                    "original_domain": "scalar text", "source_time": "linear", "source_auxiliary_storage": "map"}]}
        applicability = {"boundary": "synthetic text fixture; actual applicability tested separately"}
        builds = {"builds": [{"name": name, "binary": name, "binary_sha256": "bound"}
                             for name in ("3-go", "3-rust-timing", "3-rust-observe", "wizzy-observe")],
                  "tools": {"python": {"path": "python"}}}
        process = {"exit": 0, "timeout": False, "error": None, "panic": False, "stdout": "R 1\n", "stderr": "", "seconds": 1}
        for drift in (False, True):
            with self.subTest(drift=drift), tempfile.TemporaryDirectory() as directory:
                calls = 0

                def file_hash(path):
                    nonlocal calls
                    if str(path).endswith(".native-diagnostic.inputs.txt"):
                        calls += 1
                        return "stale" if drift and calls > 1 else "bound"
                    return "bound"

                output = Path(directory) / "output.json"
                wzi = Path(directory) / "wzi.json"
                wzi.write_text(json.dumps({"source_binding": "built-from-recorded-inputs", "build": process,
                                           "compiler_inputs": {}, "binary": {"path": "wzi", "sha256": "bound"}}))
                with patch.object(comparison, "inventory", return_value=(contract, selected)), \
                        patch.object(comparison, "load_builds", return_value=builds), \
                        patch.object(comparison, "check_drivers", return_value={}), \
                        patch.object(comparison, "input_bindings", return_value={}), \
                        patch.object(comparison, "compiler_identity", return_value={}), \
                        patch.object(comparison, "current_applicability", return_value=applicability) as applicability_query, \
                        patch.object(comparison, "sha256", side_effect=file_hash), \
                        patch.object(comparison, "stable_tools", return_value=True), \
                        patch.object(comparison, "assess", return_value={"rows": 1}), \
                        patch.object(comparison, "allocation_rows", return_value=[]), \
                        patch.object(comparison, "wizzy_allocation_rows", return_value=[]), \
                        patch.object(comparison, "retain_process", side_effect=lambda result, *_: result), \
                        patch.object(comparison, "run", return_value=process):
                    if drift:
                        with self.assertRaisesRegex(ValueError, "comparison inputs changed"):
                            comparison.measure(output, Path(directory) / "builds.json", wzi, 2, 1, 60, "text-algorithms")
                    else:
                        comparison.measure(output, Path(directory) / "builds.json", wzi, 2, 1, 60, "text-algorithms")
                applicability_query.assert_called_once_with(contract)
                self.assertEqual(calls, 2)
                result = json.loads(output.read_text())
                self.assertEqual(result["current_applicability"], applicability)
                self.assertEqual(result["complete"], not drift)
                self.assertEqual(result["materialized_inputs_stable"], not drift)

    def test_text_record_distinguishes_wire_integers_from_scalar_lengths(self):
        selected = [{"name": "scalar", "problem": 3, "numbers": oracle.encode_strings(["e\u0301"]),
                     "parameter": 0, "domain": "extension", "analytic": None}]
        contract = {"denominator": 150, "problems": [{"id": 3, "directory": "example"}]}
        applicability = {"boundary": "synthetic text fixture; actual applicability tested separately"}
        builds = {"builds": [{"name": "3-go", "binary": "go"}, {"name": "3-rust-timing", "binary": "rust"}],
                  "tools": {"python": {"path": "python"}}}
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "output.json"
            wzi = Path(directory) / "wzi.json"
            wzi.write_text(json.dumps({"source_binding": "built-from-recorded-inputs", "build": {},
                                       "compiler_inputs": {}, "binary": {"path": "wzi", "sha256": "bound"}}))
            with patch.object(comparison, "inventory", return_value=(contract, selected)), \
                    patch.object(comparison, "load_builds", return_value=builds), \
                    patch.object(comparison, "check_drivers", return_value={}), \
                    patch.object(comparison, "input_bindings", return_value={}), \
                    patch.object(comparison, "compiler_identity", return_value={}), \
                    patch.object(comparison, "current_applicability", return_value=applicability) as applicability_query, \
                    patch.object(comparison, "sha256", return_value="bound"), \
                    patch.object(comparison, "successful", return_value=True), \
                    patch.object(comparison, "write_json", wraps=comparison.write_json) as written, \
                    patch.object(comparison, "run", side_effect=RuntimeError("stop before dispatch")):
                with self.assertRaisesRegex(RuntimeError, "stop before dispatch"):
                    comparison.measure(output, Path(directory) / "builds.json", wzi, 2, 1, 60, "text-algorithms")
            applicability_query.assert_called_once_with(contract)
            self.assertEqual(written.call_args.args[1]["current_applicability"], applicability)
            row = written.call_args.args[1]["records"][0]["cases"][0]
            self.assertEqual(row["wire_integers"], 4)
            self.assertEqual(row["scalar_lengths"], [2])
            self.assertNotIn("n", row)

    def test_text_warmup_population_is_fixed_before_dispatch(self):
        for value in ("0", "2"):
            with patch("sys.stderr", new_callable=io.StringIO), patch.object(comparison, "measure") as execution:
                with self.assertRaises(SystemExit):
                    comparison.main(["--run", "--family", "text-algorithms", "--warmups", value])
                execution.assert_not_called()

    def test_closed_text_selection_is_consumed(self):
        with patch.object(comparison, "inventory", return_value=({"denominator": 150, "problems": []}, [])) as called, patch("sys.stdout", new_callable=io.StringIO) as output:
            self.assertEqual(comparison.main(["--inventory", "--family", "text-algorithms"]), 0)
            called.assert_called_once_with("text-algorithms")
            self.assertEqual(json.loads(output.getvalue())["family"], "text-algorithms")

    def test_stale_text_family_helper_oracle_and_enum_are_refused_before_execution(self):
        fields = {"tag": "WZAUDIT", "schema": 1, "family": "text-algorithms", "complete": True,
                  "tools": {}, "source_bindings": {"helper": "bound", "enum": "bound"}, "compiler_inputs": {},
                  "build_environment": {}, "go_environment": {}, "builds": [],
                  "input_bindings": {"comparison_inputs.py": "bound", "text_algorithm_oracles.py": "bound"},
                  "tools_stable": True, "source_stable": True, "compiler_inputs_stable": True, "comparison_inputs_stable": True}
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "builds.json"
            for mutate in (lambda x: x.update(family="arrays"),
                           lambda x: x["input_bindings"].update({"comparison_inputs.py": "stale"}),
                           lambda x: x["input_bindings"].update({"text_algorithm_oracles.py": "stale"}),
                           lambda x: x["source_bindings"].update(helper="stale"),
                           lambda x: x["source_bindings"].update(enum="stale")):
                bad = copy.deepcopy(fields)
                mutate(bad)
                path.write_text(json.dumps(bad))
                with patch.object(comparison, "check_drivers", return_value=fields["source_bindings"]), patch.object(comparison, "input_bindings", return_value=fields["input_bindings"]), patch.object(comparison, "run") as execution:
                    with self.assertRaises(ValueError):
                        comparison.load_builds(path, {}, "text-algorithms")
                    execution.assert_not_called()

    @needs_retained
    def test_original_function_and_enum_regions_are_bound(self):
        contract = comparison.load_contract(family="text-algorithms")
        bindings = comparison.check_drivers(contract, "text-algorithms")
        self.assertEqual(len(bindings), 69)
        self.assertEqual(sum(len(row["helpers"]) + 1 for row in contract["problems"]), 27)
        self.assertEqual(sum(len(row["declarations"]) for row in contract["problems"]), 2)
        source = "enum Op { Add }\n\nfn helper() -> Int { 1 }\n// distinction\n\nfn main() {}\n"
        self.assertEqual(comparison.named_region(source, "enum", "Op"), "enum Op { Add }")
        self.assertIn("// distinction", comparison.named_region(source, "fn", "helper"))
        for kind, name in (("fn", "absent"), ("enum", "absent")):
            with self.assertRaises(ValueError):
                comparison.named_region(source, kind, name)

    def test_complete_output_framing_is_used_by_runner(self):
        selected = [{"name": "one", "problem": 3, "numbers": oracle.encode_strings(["abc"]),
                     "parameter": 0, "domain": "original", "analytic": None}]
        self.assertEqual(comparison.assess(selected, "R 3\n", "text-algorithms")["rows"], 1)
        for text in ("", "R 3\nR 3\n", "R 2\n", "R 3 0\n", "R none\n", "R 03\n"):
            with self.assertRaises(ValueError):
                comparison.assess(selected, text, "text-algorithms")

    @needs_retained
    def test_text_case_schema_and_recipe_fields_are_closed(self):
        document = json.loads((comparison.TEXT_ALGORITHMS / "cases.json").read_text())
        for mutate in (lambda x: x.update(schema=True), lambda x: x.update(unknown=True),
                           lambda x: x["cases"][0]["strings"][0].update(unknown=True)):
            bad = copy.deepcopy(document)
            mutate(bad)
            with self.assertRaises(ValueError):
                oracle.cases(bad)

    @needs_retained
    def test_native_diagnostic_population_is_fixed_and_not_a_full_native_pass(self):
        document = json.loads((comparison.TEXT_ALGORITHMS / "cases.json").read_text())
        bad = copy.deepcopy(document)
        bad["native_diagnostics"][0] = "lc3-max-repeated"
        with self.assertRaises(ValueError):
            oracle.cases(bad)
        bad = copy.deepcopy(document)
        row = next(row for row in bad["cases"] if row["name"] == "lc3-native-primary-example")
        row["strings"] = [{"kind": "literal", "values": [97]}]
        with self.assertRaises(ValueError):
            oracle.cases(bad)


if __name__ == "__main__":
    unittest.main()

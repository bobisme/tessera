"""Run `python examples/refine.py` from the repository root after a release build."""
import subprocess

from session import request


SPEC = """requires input length ≥ 2
ensures result length = 2"""


def main():
    print(SPEC)
    with subprocess.Popen(
        ["target/release/tessera", "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as server:
        examples = []
        while True:
            result = request(server, "tessera/refine", spec=SPEC, examples=examples)
            if result["status"] == "candidate":
                break
            if result["status"] != "question":
                print("No further question:", result["status"])
                return
            question = result["question"]
            print("\nInput:", question["input"])
            answers = question["answers"]
            for i, answer in enumerate(answers, 1):
                print(f'  {i}. {answer["output"]}')
            choice = input("Which result do you want? [number, Enter to skip] ").strip()
            if choice not in {str(i) for i in range(1, len(answers) + 1)}:
                return
            examples.append({
                "input": question["input"],
                "output": answers[int(choice) - 1]["output"],
            })

        candidate = result["options"][0]
        print("\nProposed additions:", *candidate["additions"], sep="\n  ")
        if input("Accept and certify this interpretation? [y/N] ").strip().lower() != "y":
            return
        program = request(
            server, "tessera/synthesize", spec=candidate["spec"], certify="selection"
        )
        print("\nCertified revision", program["revision"])
        print(program["text"])


if __name__ == "__main__":
    main()

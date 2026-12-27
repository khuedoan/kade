from datetime import timedelta

machine.start()
machine.wait_for_console_text(r"Started backdoor\.service", timeout=timedelta(minutes=15))
machine.wait_for_unit("multi-user.target")

cases = machine.succeed("cat /mnt/kade/network-cases").splitlines()
if not cases:
    raise AssertionError("No network tests in /mnt/kade/network-cases")
if any(not test.strip() for test in cases):
    raise AssertionError("Empty test name in /mnt/kade/network-cases")

for test in cases:
    with subtest(test):
        result = machine.succeed(
            "runuser -u dev -- bash -ec '"
            "source /mnt/kade/env; export KADE_TEST_BIN_DIR=/mnt/kade KADE_TEST_VM=1; "
            "export MESA_SHADER_CACHE_DIR=$HOME/.cache; "
            "exec unshare --user --map-current-user --keep-caps --net "
            f"/mnt/kade/desktop-e2e --ignored --nocapture --exact {test}'",
            timeout=timedelta(minutes=30),
        )
        print(result)
        if "test result: ok. 1 passed;" not in result:
            raise AssertionError(f"Expected exactly one passing network test for {test}")

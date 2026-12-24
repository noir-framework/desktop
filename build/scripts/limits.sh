# Sourced by gate.sh, build.sh and build-linux.sh: the rules for heavy runs on a shared PC (CONTRIBUTING.md, "Heavy
# runs"). Every project's sessions share this machine, and on 2026-11-30 test runs started on the host made WSL2
# unusable. So everything heavy runs in a container, through capped_run (docker run) or capped_build (docker build):
#
# - named test-<project>-<suite>-<HHMM> (LIMITS_PROJECT, default noirapi-desktop; build scripts set the app's name),
#   with --rm, so each run is visible and nothing is left behind;
# - capped at 4 CPUs pinned to 0-3, 4 GB of memory with no swap beyond it, and 100 MB/s of disk reads and writes on
#   the disk under / (WSL2: /dev/sdd; DOCKER_DISK overrides it, and where it is no block device, as on a CI runner
#   with DOCKER_DISK=none, only CPU and memory are capped). Tools inside use at most 4 workers (CARGO_BUILD_JOBS);
# - at most 2 at once: a run waits while 2 test- containers already run (checked every 60 s).
#
# A run that needs more than these limits needs the user's explicit permission first, not a higher number here.
DOCKER_DISK=${DOCKER_DISK:-$(findmnt -n -o SOURCE / 2> /dev/null)}
LIMITS_PROJECT=${LIMITS_PROJECT:-noirapi-desktop}
LIMITS=(--cpus=4 --cpuset-cpus=0-3 --memory=4g --memory-swap=4g --pids-limit=4096 -e CARGO_BUILD_JOBS=4)
# These containers run other people's code (crates' build scripts, npm, Composer): root in there keeps only what the
# scripts use, writing into the mounted folders and handing the files back to their owner.
LIMITS+=(--security-opt no-new-privileges --cap-drop=ALL --cap-add=CHOWN --cap-add=DAC_OVERRIDE --cap-add=FOWNER)
if [ -b "$DOCKER_DISK" ]; then
    LIMITS+=(--device-read-bps "$DOCKER_DISK:100mb" --device-write-bps "$DOCKER_DISK:100mb")
fi
# docker build (the classic builder) takes CPU and memory limits, not disk I/O ones
BUILD_LIMITS=(--cpu-period=100000 --cpu-quota=400000 --cpuset-cpus=0-3 --memory=4g --memory-swap=4g)

# Waits until fewer than 2 test- containers run.
wait_for_slot() {
    local running
    while running=$(docker ps -q --filter 'name=^test-' | wc -l) && [ "$running" -ge 2 ]; do
        echo "== $running test containers are running (2 at most): waiting for one to end"
        sleep 60
    done
}

# test-<project>-<suite>-<HHMM>, with -2, -3, … when that name is taken (two runs in the same minute).
test_container_name() {
    local base name n=1
    base="test-$LIMITS_PROJECT-$1-$(date +%H%M)"
    name=$base
    while docker container inspect "$name" > /dev/null 2>&1; do
        n=$((n + 1))
        name="$base-$n"
    done
    echo "$name"
}

# capped_run <suite> <docker run arguments…>: docker run --rm, named and capped, once a slot is free.
capped_run() {
    local suite=$1
    shift
    wait_for_slot
    docker run --rm --name "$(test_container_name "$suite")" "${LIMITS[@]}" "$@"
}

# capped_build <docker build arguments…>: docker build, capped, once a slot is free.
capped_build() {
    wait_for_slot
    docker build "${BUILD_LIMITS[@]}" "$@"
}

# Sourced by gate.sh and build.sh: every container they run is capped at 4 CPUs, 8 GB of memory (no swap beyond it)
# and 100 MB/s of disk reads and writes, so a runaway build or test cannot take the PC down (it did once: a test run
# without limits ate all memory). The disk is the one under /var/lib/docker (DOCKER_DISK overrides it); where that is
# no block device (Docker Desktop's VM), only CPU and memory are capped.
DOCKER_DISK=${DOCKER_DISK:-$(df --output=source /var/lib/docker 2> /dev/null | tail -1)}
LIMITS=(--cpus=4 --memory=8g --memory-swap=8g -e CARGO_BUILD_JOBS=4)
if [ -b "$DOCKER_DISK" ]; then
    LIMITS+=(--device-read-bps "$DOCKER_DISK:100mb" --device-write-bps "$DOCKER_DISK:100mb")
fi
# docker build (the classic builder of Docker 20.10) takes CPU and memory limits, not disk I/O ones
BUILD_LIMITS=(--cpu-period=100000 --cpu-quota=400000 --memory=8g --memory-swap=8g)

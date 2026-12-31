// SPDX-License-Identifier: Apache-2.0
// Sync and publish guest compiler outputs. Exercise interrupted copies and failed
// publication on a private recovery disk, then resume from a verified byte prefix.
#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#define CHECK(expr) do { if (!(expr)) { \
    fprintf(stderr, "m18-guard: line %d: %s (errno=%d)\n", __LINE__, #expr, errno); \
    return 1; \
} } while (0)

static const char pending[] = "recovered.next";
static const char published[] = "recovered";

static int publish(const char *from, const char *to) {
    int fd = open(from, O_RDONLY);
    struct stat info;
    CHECK(fd >= 0 && fstat(fd, &info) == 0);
    CHECK(S_ISREG(info.st_mode) && info.st_size > 0);
    CHECK(fsync(fd) == 0 && close(fd) == 0);
    CHECK(rename(from, to) == 0);
    return 0;
}

static int write_all(int fd, const char *bytes, size_t size) {
    while (size) {
        ssize_t n = write(fd, bytes, size);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return -1;
        bytes += n;
        size -= (size_t)n;
    }
    return 0;
}

static int read_exact(int fd, char *bytes, size_t size) {
    while (size) {
        ssize_t n = read(fd, bytes, size);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return -1;
        bytes += n;
        size -= (size_t)n;
    }
    return 0;
}

static int interrupt_copy(const char *source) {
    int ready[2], proceed[2];
    CHECK(pipe(ready) == 0 && pipe(proceed) == 0);
    pid_t child = fork();
    CHECK(child >= 0);
    if (!child) {
        close(ready[0]);
        close(proceed[1]);
        int input = open(source, O_RDONLY);
        int output = open(pending, O_WRONLY | O_EXCL | O_CREAT, 0644);
        char buf[4096];
        ssize_t n;
        if (read_exact(input, buf, sizeof buf) ||
            write_all(output, buf, sizeof buf) || fsync(output)) _exit(2);
        if (write(ready[1], "!", 1) != 1) _exit(3);
        // Do not let a fast publisher win the cancellation race.
        if (read(proceed[0], buf, 1) != 1) _exit(4);
        while ((n = read(input, buf, sizeof buf)) > 0)
            if (write_all(output, buf, (size_t)n)) _exit(5);
        _exit(n < 0 || close(output) || publish(pending, published));
    }
    close(ready[1]);
    close(proceed[0]);
    char token;
    int status;
    int signalled = read_exact(ready[0], &token, 1);
    close(ready[0]);
    int cancelled = kill(child, SIGKILL);
    // A failed kill must release the child waiting for permission to publish.
    if (cancelled != 0) close(proceed[1]);
    pid_t result;
    do result = waitpid(child, &status, 0); while (result < 0 && errno == EINTR);
    if (cancelled == 0) close(proceed[1]);
    CHECK(signalled == 0 && token == '!' && cancelled == 0 && result == child);
    CHECK(WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL);
    struct stat before, after;
    CHECK(stat(published, &before) == -1 && errno == ENOENT);
    int fd = open(pending, O_RDWR);
    CHECK(fd >= 0 && fstat(fd, &before) == 0 && before.st_size == 4096);
    // Reach the actual ext4 per-file limit without consuming the rest of the disk.
    CHECK(lseek(fd, 256 * 1024 * 1024, SEEK_SET) == 256 * 1024 * 1024);
    CHECK(write(fd, "!", 1) == -1 && errno == ENOSPC);
    CHECK(fstat(fd, &after) == 0 && before.st_size == after.st_size && close(fd) == 0);
    CHECK(mkdir("denied", 0755) == 0);
    CHECK(rename(pending, "denied") == -1 && errno == EISDIR);
    CHECK(stat(pending, &after) == 0 && before.st_size == after.st_size);
    puts("[M18:GUARD] publisher=SIGKILL quota=ENOSPC rename=EISDIR");
    return 0;
}

static int resume_copy(const char *source) {
    int input = open(source, O_RDONLY);
    int output = open(pending, O_RDWR);
    struct stat prior, full;
    char expected[4096], actual[4096];
    CHECK(input >= 0 && output >= 0 && fstat(output, &prior) == 0 && fstat(input, &full) == 0);
    CHECK(prior.st_size == (off_t)sizeof actual && prior.st_size < full.st_size);
    size_t size = (size_t)prior.st_size;
    CHECK(read_exact(input, expected, size) == 0 && read_exact(output, actual, size) == 0);
    CHECK(!memcmp(expected, actual, size));
    ssize_t n;
    while ((n = read(input, actual, sizeof actual)) > 0)
        CHECK(write_all(output, actual, (size_t)n) == 0);
    CHECK(n == 0 && close(input) == 0 && close(output) == 0);
    return publish(pending, published);
}

int main(int argc, char **argv) {
    if (argc == 4 && !strcmp(argv[1], "publish")) return publish(argv[2], argv[3]);
    if (argc == 3 && !strcmp(argv[1], "interrupt")) return interrupt_copy(argv[2]);
    if (argc == 3 && !strcmp(argv[1], "resume")) return resume_copy(argv[2]);
    fputs("m18-guard: expected publish FROM TO, interrupt SOURCE or resume SOURCE\n", stderr);
    return 2;
}

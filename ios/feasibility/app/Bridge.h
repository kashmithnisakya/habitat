// The Rust library's functions, for Swift. See rust/src/lib.rs.
#include <stdint.h>

// Each of these returns text that must be passed to habitat_feasibility_free.
char *habitat_feasibility_run_checks(const char *dir);
char *habitat_feasibility_measure(const char *dir, const char *mode, const char *guest, int64_t app_ms);

void habitat_feasibility_free(char *text);

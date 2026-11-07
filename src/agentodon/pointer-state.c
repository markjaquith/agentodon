/* Read-only mouse-button state for safe divider dragging. */
#include <ApplicationServices/ApplicationServices.h>
#include <stdio.h>
#include <time.h>

int main(void) {
	struct timespec now;
	if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return 1;
	bool down = CGEventSourceButtonState(kCGEventSourceStateCombinedSessionState,
		kCGMouseButtonLeft);
	printf("{\"down\":%s,\"time\":%.9f}\n", down ? "true" : "false",
		(double)now.tv_sec + (double)now.tv_nsec / 1e9);
	return 0;
}

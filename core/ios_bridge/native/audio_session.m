#import <AVFAudio/AVFAudio.h>
#import <stdatomic.h>

#import "common.h"

typedef void (*MoosyncInterruptionCallback)(bool began, bool shouldResume);
typedef void (*MoosyncRouteChangeCallback)(void);

static MoosyncInterruptionCallback interruptionCallback;
static MoosyncRouteChangeCallback routeChangeCallback;
static atomic_bool outputStalled;

bool moosync_ios_configure_audio_session(void) {
    NSError *error = nil;
    if (![AVAudioSession.sharedInstance setCategory:AVAudioSessionCategoryPlayback
                                               mode:AVAudioSessionModeDefault
                                            options:0
                                              error:&error]) {
        NSLog(@"Moosync: failed to set the audio session category: %@", error);
        return false;
    }
    return true;
}

void moosync_ios_activate_audio_session(void) {
    NSError *error = nil;
    if (![AVAudioSession.sharedInstance setActive:YES error:&error]) {
        NSLog(@"Moosync: failed to activate the audio session: %@", error);
    }
}

/// Whether an interruption ended without iOS asking the app to resume. The audio
/// unit stays stopped then, so the output has to be reopened before playing.
bool moosync_ios_take_output_stalled(void) {
    return atomic_exchange(&outputStalled, false);
}

void moosync_ios_observe_interruptions(MoosyncInterruptionCallback callback) {
    interruptionCallback = callback;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
      [NSNotificationCenter.defaultCenter
          addObserverForName:AVAudioSessionInterruptionNotification
                      object:nil
                       queue:nil
                  usingBlock:^(NSNotification *notification) {
                    NSUInteger type =
                        [notification.userInfo[AVAudioSessionInterruptionTypeKey] unsignedIntegerValue];
                    if (type == AVAudioSessionInterruptionTypeBegan) {
                        atomic_store(&outputStalled, true);
                        interruptionCallback(true, false);
                        return;
                    }
                    NSUInteger options =
                        [notification.userInfo[AVAudioSessionInterruptionOptionKey] unsignedIntegerValue];
                    bool shouldResume = (options & AVAudioSessionInterruptionOptionShouldResume) != 0;
                    if (shouldResume) {
                        atomic_store(&outputStalled, false);
                    }
                    interruptionCallback(false, shouldResume);
                  }];
    });
}

void moosync_ios_observe_route_changes(MoosyncRouteChangeCallback callback) {
    routeChangeCallback = callback;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
      [NSNotificationCenter.defaultCenter
          addObserverForName:AVAudioSessionRouteChangeNotification
                      object:nil
                       queue:nil
                  usingBlock:^(NSNotification *notification) {
                    NSUInteger reason =
                        [notification.userInfo[AVAudioSessionRouteChangeReasonKey]
                            unsignedIntegerValue];
                    if (reason == AVAudioSessionRouteChangeReasonOldDeviceUnavailable &&
                        routeChangeCallback != NULL) {
                        routeChangeCallback();
                    }
                  }];
    });
}

#import <Foundation/Foundation.h>
#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

typedef void (*MoosyncStringCallback)(const char *value);

/// Runs `block` on the main thread, immediately when already there.
static inline void MoosyncOnMain(dispatch_block_t block) {
    if (NSThread.isMainThread) {
        block();
    } else {
        dispatch_async(dispatch_get_main_queue(), block);
    }
}

static inline NSString *_Nullable MoosyncString(const char *_Nullable value) {
    return value != NULL ? [NSString stringWithUTF8String:value] : nil;
}

/// The key window of the app's foreground scene.
UIWindow *_Nullable MoosyncKeyWindow(void);

/// The controller that new modals have to be presented from.
UIViewController *_Nullable MoosyncTopViewController(void);

NS_ASSUME_NONNULL_END

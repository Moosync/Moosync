#import "common.h"

typedef void (*MoosyncInsetsCallback)(float top, float bottom);
typedef void (*MoosyncLifecycleCallback)(bool active);

static MoosyncStringCallback deepLinkCallback;
static MoosyncInsetsCallback insetsCallback;
static MoosyncLifecycleCallback lifecycleCallback;
static NSMutableArray<NSString *> *pendingLinks;

UIWindow *MoosyncKeyWindow(void) {
    UIWindow *fallback = nil;
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:UIWindowScene.class]) {
            continue;
        }
        for (UIWindow *window in ((UIWindowScene *)scene).windows) {
            if (window.isKeyWindow) {
                return window;
            }
            fallback = fallback ?: window;
        }
    }
    return fallback;
}

UIViewController *MoosyncTopViewController(void) {
    UIViewController *controller = MoosyncKeyWindow().rootViewController;
    while (controller.presentedViewController != nil &&
           !controller.presentedViewController.isBeingDismissed) {
        controller = controller.presentedViewController;
    }
    return controller;
}

static void deliverLink(NSString *link) {
    if (deepLinkCallback != NULL) {
        deepLinkCallback(link.UTF8String);
        return;
    }
    // A link that launched the app arrives before the UI has registered.
    pendingLinks = pendingLinks ?: [NSMutableArray array];
    [pendingLinks addObject:link];
}

static void reportInsets(void) {
    UIWindow *window = MoosyncKeyWindow();
    if (window != nil && insetsCallback != NULL) {
        insetsCallback(window.safeAreaInsets.top, window.safeAreaInsets.bottom);
    }
}

/// Named in the app's `UIApplicationSceneManifest`. Slint attaches its window to
/// the scene by itself, so this only has to forward opened URLs.
@interface MoosyncSceneDelegate : UIResponder <UIWindowSceneDelegate>
@end

@implementation MoosyncSceneDelegate

- (void)scene:(UIScene *)scene
    willConnectToSession:(UISceneSession *)session
                 options:(UISceneConnectionOptions *)options {
    [self scene:scene openURLContexts:options.URLContexts];
}

- (void)scene:(UIScene *)scene openURLContexts:(NSSet<UIOpenURLContext *> *)contexts {
    for (UIOpenURLContext *context in contexts) {
        if ([context.URL.scheme.lowercaseString isEqualToString:@"moosync"]) {
            deliverLink(context.URL.absoluteString);
        }
    }
}

- (void)sceneDidBecomeActive:(UIScene *)scene {
    dispatch_async(dispatch_get_main_queue(), ^{
      reportInsets();
    });
    if (lifecycleCallback != NULL) {
        lifecycleCallback(true);
    }
}

- (void)sceneDidEnterBackground:(UIScene *)scene {
    if (lifecycleCallback != NULL) {
        lifecycleCallback(false);
    }
}

- (void)windowScene:(UIWindowScene *)scene
    didUpdateCoordinateSpace:(id<UICoordinateSpace>)previousSpace
        interfaceOrientation:(UIInterfaceOrientation)previousOrientation
             traitCollection:(UITraitCollection *)previousTraits {
    dispatch_async(dispatch_get_main_queue(), ^{
      reportInsets();
    });
}

@end

void moosync_ios_set_deep_link_callback(MoosyncStringCallback callback) {
    MoosyncOnMain(^{
      deepLinkCallback = callback;
      NSArray<NSString *> *links = pendingLinks;
      pendingLinks = nil;
      for (NSString *link in links) {
          deliverLink(link);
      }
    });
}

void moosync_ios_set_insets_callback(MoosyncInsetsCallback callback) {
    MoosyncOnMain(^{
      insetsCallback = callback;
    });
}

void moosync_ios_set_lifecycle_callback(MoosyncLifecycleCallback callback) {
    MoosyncOnMain(^{
      lifecycleCallback = callback;
    });
}

bool moosync_ios_open_url(const char *value) {
    NSString *string = MoosyncString(value);
    NSURL *url = string != nil ? [NSURL URLWithString:string] : nil;
    if (url == nil) {
        return false;
    }
    MoosyncOnMain(^{
      [UIApplication.sharedApplication openURL:url options:@{} completionHandler:nil];
    });
    return true;
}

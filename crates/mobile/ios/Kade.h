#import <UIKit/UIKit.h>

void kade_frame(int64_t token, const uint8_t * _Nullable pixels, size_t stride);
void kade_preview(int64_t token, const uint8_t * _Nonnull pixels, size_t length);

// Selectors implemented by GPUI's Rust text input view.
@interface UIView (KadeInput)
- (void)pasteText:(NSString * _Nonnull)text;
- (void)accessoryHeightChanged:(double)height;
- (void)sendKey:(NSString * _Nonnull)key;
@end

#import <Foundation/Foundation.h>
#import <PDFKit/PDFKit.h>
#include <stdlib.h>
#include <string.h>

/// Extract plain UTF-8 text from a PDF file using Apple's native PDFKit (CoreGraphics/Quartz).
/// Safely handles Korean/CJK CIDFonts, HWP-exported PDFs, and skips encrypted/malformed PDFs without crashing.
/// Caller must free the returned pointer with `betterindex_free_string`.
char *betterindex_extract_pdf_text(const char *path_utf8, size_t max_bytes, size_t max_pages) {
    if (path_utf8 == NULL || max_bytes == 0) {
        return NULL;
    }

    @autoreleasepool {
        @try {
            NSString *pathStr = [NSString stringWithUTF8String:path_utf8];
            if (pathStr == nil) {
                return NULL;
            }
            NSURL *url = [NSURL fileURLWithPath:pathStr];
            PDFDocument *doc = [[PDFDocument alloc] initWithURL:url];
            if (doc == nil || doc.isLocked) {
                return NULL;
            }

            NSUInteger pageCount = doc.pageCount;
            if (pageCount == 0) {
                return NULL;
            }
            if (max_pages > 0 && pageCount > max_pages) {
                pageCount = max_pages;
            }

            NSMutableString *buffer = [NSMutableString stringWithCapacity:4096];
            size_t approxBytes = 0;

            for (NSUInteger i = 0; i < pageCount; i++) {
                @autoreleasepool {
                    PDFPage *page = [doc pageAtIndex:i];
                    if (page == nil) {
                        continue;
                    }
                    NSString *pageText = page.string;
                    if (pageText == nil || pageText.length == 0) {
                        continue;
                    }
                    if (buffer.length > 0) {
                        [buffer appendString:@"\n"];
                        approxBytes += 1;
                    }
                    [buffer appendString:pageText];
                    approxBytes += [pageText lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
                    if (approxBytes >= max_bytes) {
                        break;
                    }
                }
            }

            if (buffer.length == 0) {
                return NULL;
            }

            const char *utf8 = [buffer UTF8String];
            if (utf8 == NULL) {
                return NULL;
            }

            size_t len = strlen(utf8);
            if (len > max_bytes) {
                // Truncate safely on a UTF-8 character boundary
                len = max_bytes;
                while (len > 0 && (((unsigned char)utf8[len]) & 0xC0) == 0x80) {
                    len--;
                }
            }

            char *out = (char *)malloc(len + 1);
            if (out == NULL) {
                return NULL;
            }
            memcpy(out, utf8, len);
            out[len] = '\0';
            return out;
        } @catch (NSException *exception) {
            return NULL;
        }
    }
}

void betterindex_free_string(char *ptr) {
    if (ptr != NULL) {
        free(ptr);
    }
}

#include <stddef.h>

typedef struct _WebKitWebsiteDataManager WebKitWebsiteDataManager;

/* The real function is variadic. Declare it here so this file does not
   include the WebKit headers, which pull in libsoup. */
WebKitWebsiteDataManager *webkit_website_data_manager_new(const char *first_option_name, ...);

WebKitWebsiteDataManager *mancer_page_data_manager(const char *data, const char *cache) {
    return webkit_website_data_manager_new(
        "base-data-directory", data,
        "base-cache-directory", cache,
        NULL);
}

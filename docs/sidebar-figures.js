// 目次（左の欄）の「作る」の終わりに、Archify で描いたページ（docs/src/figures/ の HTML）への link を足す。
// 表ごとの解説（figures/tables.html）は目次に載せず、ERD の札「表ごとの解説」から開く。
// どれも md のページでないので SUMMARY.md には載せられない
// （載せると mdBook が md として読み、print.html に HTML をまるごと入れる）。docs/book.toml の additional-js。
(function () {
    var pages = [
        ["figures/erd.html", "DB の ER 図"],
    ];
    var list = document.querySelector("mdbook-sidebar-scrollbox ol.chapter");
    if (!list) return;
    var numbers = list.querySelectorAll(":scope > li.chapter-item > .chapter-link-wrapper > a > strong");
    var last = numbers.length ? parseInt(numbers[numbers.length - 1].textContent, 10) : 0;
    var root = typeof path_to_root === "string" ? path_to_root : "";
    pages.forEach(function (page, i) {
        var item = document.createElement("li");
        item.className = "chapter-item expanded";
        var wrapper = document.createElement("span");
        wrapper.className = "chapter-link-wrapper";
        var link = document.createElement("a");
        link.href = root + page[0];
        if (last > 0) {
            var number = document.createElement("strong");
            number.setAttribute("aria-hidden", "true");
            number.textContent = (last + 1 + i) + ".";
            link.appendChild(number);
            link.appendChild(document.createTextNode(" "));
        }
        link.appendChild(document.createTextNode(page[1]));
        wrapper.appendChild(link);
        item.appendChild(wrapper);
        list.appendChild(item);
    });
})();

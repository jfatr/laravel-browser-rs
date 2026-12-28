//! What each selector finds on both engines, and steps on what it finds: those that have to work and
//! those that have to fail. The form is that of `differences`.
use super::differences::Case;

const NAMES: &str = "<button id=exact>Save</button><button id=longer>Save all</button><button id=other>Safe</button>\
    <button id=lower>save</button><a id=link href=#>Save</a><div id=text>Save</div>";

const KNOWN: &str = "<form><input id=i1 type=radio name=r checked><input id=i2 type=number min=1 max=5 value=3><input id=i3 type=number min=1 max=5 value=9><button id=b1 name=save>Save</button></form><details id=d1 open><summary>S</summary></details><details id=d2></details><p id=p1 lang=es dir=rtl>Uno</p><p id=p2 lang=es-MX>Dos</p><ul><li id=l1 class=a>A</li><li id=l2>B</li><li id=l3 class=a>C</li><li id=l4>D</li></ul><b id=x1 data-testid=row:1></b><b id=x2 data-testid='row 1'></b><b id=x3 data-test=a.b></b><b id=x4 data-test-id=a/b></b><b id=a:b></b><a id=a1 href=/panel title='Open it'>Panel</a><label>User name <input id=i4 placeholder='Your name'></label>";

pub const CASES: &[Case] = &[
    // --- What browser-selectors.php of laravel-testing-rs admits ----------------------------------
    (
        "css: states and places that the browser knows",
        KNOWN,
        "ids input:default\nids input:in-range\nids input:out-of-range\nids input:autofill\nids input:user-invalid\nids input:user-valid\nids details:open\nids details:modal\nids p:lang(es)\nids p:lang(es-MX)\nids p:dir(rtl)\nids li:nth-child(2 of .a)\nids li:nth-last-child(1 of li.a)\nids a:visited",
    ),
    (
        "css: names of the browser in any case",
        KNOWN,
        "ids li:nth-child(2N)\nids li:nth-child(EVEN)\nids LI:FIRST-CHILD\nids li:Nth-Child(2)\nids input:CHECKED",
    ),
    (
        "attributes with any value",
        KNOWN,
        "ids data-testid=row:1\nids data-testid=row 1\nids data-test=a.b\nids data-test-id=a/b\nids id=a:b\nids data-testid=row:2",
    ),
    (
        "expressions in every engine",
        KNOWN,
        "ids role=button[name=/^s/i]\nids internal:role=link[name=/^s/i]\nids internal:label=/user NAME/i\nids internal:label=/user NAME/\nids internal:attr=[title=/^open/i]\nids internal:attr=[placeholder=/name$/]\nids internal:testid=[data-testid=/row.1/]\nids li >> internal:has-text=/^(a|b)$/i\nids internal:text=/^d(os)?$/i\nids p >> internal:has-not-text=/u/i",
    ),
    // --- A button by its name --------------------------------------------------------------------
    (
        "role: part of a name, in any case",
        NAMES,
        "ids internal:role=button[name=\"Save\"i]\nids internal:role=button[name=\"SAVE A\"i]\nids internal:role=button[name=\"Sav e\"i]\nids internal:role=link[name=\"save\"i]\nids internal:role=button",
    ),
    (
        "role: whole name, in its case",
        NAMES,
        "ids internal:role=button[name=\"Save\"s]\nids internal:role=button[name=\"save\"s]\nids internal:role=button[name=\"Sav\"s]\nids internal:role=button[name=\"Save\"]\nids role=button[name=\"Save\"]\nids role=button[name=\"Save\"i]\nids role=button[name*=\"ave\"]",
    ),
    (
        "role: name by an expression",
        NAMES,
        "ids internal:role=button[name=/^sa.e$/i]\nids internal:role=button[name=/^Save/]\nids role=button[name=/all/]",
    ),
    (
        "role: white space of names",
        "<button id=a>  Save \n  <b>all</b> </button><button id=b>Save&nbsp;all</button><button id=c>Sa&shy;ve all</button><button id=d><div>Save</div><div>all</div></button><button id=e><i>Save</i><i>all</i></button><button id=f>Save<br>all</button>",
        "ids internal:role=button[name=\"Save all\"s]\nids internal:role=button[name=\"  Save   all \"s]\nids internal:role=button[name=\"Saveall\"i]",
    ),
    (
        "role: signs in a name",
        "<button id=a>Say \"hi\"</button><button id=b>a >> b</button><button id=c>c\\d</button><button id=d>[x] (y)</button><button id=e>it's</button><button id=f>50% & más €</button>",
        "ids internal:role=button[name=\"Say \\\"hi\\\"\"i]\nids internal:role=button[name=\"a >> b\"i]\nids internal:role=button[name=\"c\\\\d\"i]\nids internal:role=button[name=\"[x] (y)\"s]\nids internal:role=button[name=\"it's\"s]\nids internal:role=button[name=\"50% & más €\"s]",
    ),
    (
        "role: click a button by its name",
        "<button id=a>Save</button><button id=b>Cancel</button>",
        "click internal:role=button[name=\"save\"i]\nclick internal:role=button[name=\"Cancel\"s]",
    ),
    (
        "role: click a similar name",
        "<button id=a>Saved</button>",
        "click internal:role=button[name=\"Saves\"i]",
    ),
    (
        "role: click a name in another case",
        "<button id=a>Save</button>",
        "click internal:role=button[name=\"save\"s]",
    ),
    (
        "role: click a whole name that is a part",
        "<button id=a>Save all</button>",
        "click internal:role=button[name=\"Save\"s]",
    ),
    (
        "role: click a part that two names have",
        NAMES,
        "click internal:role=button[name=\"Save\"i]",
    ),
    (
        "role: click a hidden button",
        "<button id=a hidden>Save</button>",
        "click internal:role=button[name=\"Save\"i]",
    ),
    (
        "role: click a button without a name",
        "<button id=a></button>",
        "click internal:role=button[name=\"Save\"i]",
    ),
    (
        "role: click a covered button",
        "<button id=a>Save</button><div style='position:fixed;inset:0'></div>",
        "click internal:role=button[name=\"Save\"i]",
    ),
    (
        "role: click a disabled button",
        "<button id=a disabled>Save</button>",
        "ids internal:role=button[name=\"Save\"i]\nclick internal:role=button[name=\"Save\"i]",
    ),
    (
        "role: click a late button",
        "<div id=root></div><script>setTimeout(() => root.innerHTML = '<button id=a>Save</button>', 200)</script>",
        "click internal:role=button[name=\"Save\"i]",
    ),
    (
        "role: click a button that takes its name late",
        "<button id=a>Loading</button><script>setTimeout(() => a.textContent = 'Save', 200)</script>",
        "click internal:role=button[name=\"Save\"s]",
    ),
    (
        "role: click a button that goes away",
        "<button id=a disabled>Save</button><script>setTimeout(() => a.remove(), 200)</script>",
        "click internal:role=button[name=\"Save\"i]",
    ),
    (
        "role: absent before and after",
        "<button id=a>Save</button><script>setTimeout(() => a.remove(), 200)</script>",
        "visible internal:role=button[name=\"Save\"i]\nhidden internal:role=button[name=\"Save\"i]\nvisible internal:role=button[name=\"Save\"i]",
    ),
    (
        "role: still there",
        "<button id=a>Save</button>",
        "hidden internal:role=button[name=\"Save\"i]",
    ),
    (
        "role: hidden from assistive technology",
        "<button id=a>Save</button><button id=b hidden>Save</button><button id=c style='visibility:hidden'>Save</button><button id=d aria-hidden=true>Save</button>\
         <div aria-hidden=true><button id=e>Save</button></div><div style='display:none'><button id=f>Save</button></div><button id=g style='opacity:0'>Save</button>\
         <details><summary>More</summary><button id=h>Save</button></details><div style='display:contents'><button id=i>Save</button></div><button id=j aria-hidden=false>Save</button>",
        "ids internal:role=button[name=\"Save\"i]\nids internal:role=button[name=\"Save\"i][include-hidden=true]\nids internal:role=button[include-hidden]",
    ),
    (
        "role: what is a button",
        "<input id=a type=button value=Go><input id=b type=submit><input id=c type=reset><input id=d type=image alt=Go><input id=e type=file><summary id=f>Go</summary>\
         <details><summary id=g>Go</summary></details><a id=h role=button>Go</a><a id=i>Go</a><button id=j role=link>Go</button><button id=k role=presentation>Go</button>\
         <button id=l role='nothing button'>Go</button><div id=m role=BUTTON>Go</div><button id=n role=tab>Go</button><input id=o type=text value=Go><button id=p role=switch>Go</button>",
        "ids internal:role=button\nids internal:role=button[name=\"Go\"i]\nids internal:role=button[name=\"Submit\"s]\nids internal:role=button[name=\"Reset\"s]\nids internal:role=button[name=\"Choose File\"s]\nids internal:role=link",
    ),
    // --- Where a name comes from -----------------------------------------------------------------
    (
        "role: names from attributes",
        "<button id=a aria-label=Close>x</button><button id=b title=Close></button><button id=c title=Close>x</button><button id=d aria-label=' ' title=Close></button>\
         <button id=e><img alt=Close src=data:,></button><button id=f><svg><title>Close</title></svg></button><button id=g><svg aria-label=Close></svg></button><button id=h><img title=Close src=data:,></button>",
        "ids internal:role=button[name=\"Close\"s]\nids internal:role=button[name=\"x\"s]\nids internal:role=img[name=\"Close\"s]",
    ),
    (
        "role: names from other elements",
        "<span id=one>Close</span><span id=two hidden>window <b hidden>now</b></span><button id=a aria-labelledby=one>x</button><button id=b aria-labelledby='one two' aria-label=No>x</button>\
         <button id=c aria-labelledby=nothing>x</button><button id=d aria-labelledby='d one'>My</button><label for=e>Close</label><button id=e>x</button>",
        "ids internal:role=button[name=\"Close\"i]\nids internal:role=button[name=\"Close window now\"s]\nids internal:role=button[name=\"My Close\"s]\nids internal:role=button[name=\"x\"s]",
    ),
    (
        "role: names from what a button holds",
        "<button id=a>Save <span hidden>draft</span></button><button id=b>Save <span aria-hidden=true>draft</span></button><button id=c>Save <span style='position:absolute;left:-9999px'>draft</span></button>\
         <button id=d>Save <span aria-label=draft>x</span></button><button id=e>Save <script>draft</script></button><button id=f><label>Save <input value=draft></label></button>\
         <button id=g>Save <select><option>no<option selected>draft</select></button>",
        "ids internal:role=button[name=\"Save draft\"s]\nids internal:role=button[name=\"Save\"s]",
    ),
    (
        "role: names from a style sheet",
        "<style>#a::before{content:'New '}#b::after{content:attr(data-x)}#c::before{content:counter(x)}#d::before{content:'★' / 'New '}#e::before{content:'New';display:block}#f::before{content:'New ';display:none}\
         #g::before{content:'\\4e ew \\\"'}</style><button id=a>Save</button><button id=b data-x=' New'>Save</button><button id=c>Save</button><button id=d>Save</button><button id=e>Save</button><button id=f>Save</button><button id=g>Save</button>",
        "ids internal:role=button[name=\"New Save\"s]\nids internal:role=button[name=\"Save New\"s]\nids internal:role=button[name=\"Save\"s]\nids internal:role=button[name=\"New \\\"Save\"s]",
    ),
    (
        "role: names of fields",
        "<label for=a>Name</label><input id=a><label>Name <input id=b></label><input id=c placeholder=Name><input id=d title=Name placeholder=No><input id=e aria-label=Name><input id=f name=Name value=Name>\
         <label for=g>Name</label><textarea id=g></textarea><label for=h>Name</label><select id=h><option>A</select><label>Name<input id=i type=checkbox></label><label>Name<input id=j type=radio></label>\
         <label for=k hidden>Name</label><input id=k><label for=l>Name</label><label for=l>again</label><input id=l><label for=m>Name</label><input id=m type=password><label for=n>Name</label><input id=n type=number>",
        "ids internal:role=textbox[name=\"Name\"s]\nids internal:role=textbox[name=\"Name\"i]\nids internal:role=combobox[name=\"Name\"i]\nids internal:role=checkbox[name=\"Name\"i]\nids internal:role=radio[name=\"Name\"i]\nids internal:role=spinbutton[name=\"Name\"i]\nfill internal:role=textbox[name=\"Name again\"s]|x\nread-value #l",
    ),
    (
        "role: names in a shadow root",
        "<div id=host></div><div id=slotted>Save</div><script>host.attachShadow({mode:'open'}).innerHTML = '<span id=l>Save</span><button id=in aria-labelledby=l>x</button><button id=out aria-labelledby=slotted>x</button><button id=slot><slot></slot></button>'; host.append('Save')</script>",
        "ids internal:role=button[name=\"Save\"s]\nids internal:role=button[name=\"x\"s]\nids #host >> internal:role=button\nids #host button",
    ),
    // --- Other roles and states ------------------------------------------------------------------
    (
        "role: other roles",
        "<h1 id=h>T</h1><h3 id=h3>T</h3><div id=hr role=heading aria-level=3>T</div><ul id=ul><li id=li>T</ul><ul id=none role=none><li id=no>T</ul><nav id=nav></nav><main id=main></main><header id=hd></header><article><header id=hx></header></article>\
         <section id=s1></section><section id=s2 aria-label=x></section><form id=f1></form><form id=f2 aria-label=x></form><table id=t><tr id=tr><th id=th>A<th id=th2>B<tr id=tr2><td id=td>1<td id=td2>2</table><dialog id=dl open>x</dialog>\
         <img id=im alt=x src=data:,><img id=im0 alt='' src=data:,><p id=p>x</p><hr id=sep><input id=se type=search><input id=ra type=range><progress id=pr></progress><fieldset id=fs></fieldset><output id=ou></output>\
         <select id=lb multiple><option id=op>x</select><input id=cb list=dt><datalist id=dt></datalist><a id=an>x</a><div id=al role=alert>x</div><div id=tb role=tab>x</div>",
        "ids role=heading\nids role=heading[level=3]\nids role=listitem\nids role=list\nids role=navigation\nids role=banner\nids role=region\nids role=form\nids role=table\nids role=row\nids role=columnheader\nids role=cell\nids role=dialog\nids role=img\n\
         ids role=presentation\nids role=paragraph\nids role=separator\nids role=searchbox\nids role=slider\nids role=progressbar\nids role=group\nids role=status\nids role=listbox\nids role=option\nids role=combobox\nids role=link\nids role=alert\nids role=tab",
    ),
    (
        "role: states",
        "<input id=a type=checkbox checked><input id=b type=checkbox><div id=c role=checkbox aria-checked=mixed>x</div><button id=d aria-pressed=true>x</button><button id=e disabled>x</button><button id=f aria-expanded=false>x</button>\
         <div id=g role=tab aria-selected=true>x</div><div id=h role=tab>x</div><fieldset disabled><button id=i>x</button></fieldset><div aria-disabled=true><button id=j>x</button></div><button id=k aria-expanded=true>x</button>",
        "ids role=checkbox[checked]\nids role=checkbox[checked=false]\nids role=checkbox[checked=\"mixed\"]\nids role=checkbox[checked=mixed]\nids role=button[pressed]\nids role=button[disabled]\nids role=button[disabled=false]\nids role=button[expanded=false]\nids role=button[expanded]\nids role=tab[selected]\nids role=tab[selected=false]",
    ),
    (
        "role: descriptions",
        "<p id=t>Now</p><button id=a aria-describedby=t>x</button><button id=b title=Now>x</button><button id=c aria-description='Now or later'>x</button>",
        "ids internal:role=button[description=\"now\"i]\nids internal:role=button[description=\"Now\"s]",
    ),
    (
        "aria-disabled on what can't be disabled",
        "<p id=a aria-disabled=true>x</p><div id=b role=button aria-disabled=true>x</div><div id=c aria-disabled=true><div id=d role=button>x</div></div>",
        "click #a\nclick #d",
    ),
    // --- internal:text and its kin ----------------------------------------------------------------
    (
        "text: given texts",
        "<div id=d>Save <b id=b>it</b></div><p id=p>save</p><input id=i type=submit value=Save><button id=u>Saved</button><p id=h hidden>Save</p><p id=q>say \"x\" >> y</p><p id=s>c\\d</p>",
        "ids internal:text=\"save\"i\nids internal:text=\"Save\"s\nids internal:text=\"save it\"i\nids internal:text=\"Save it\"s\nids internal:text=\"Save\"\nids internal:text=/^sav/i\nids internal:text=\"say \\\"x\\\" >> y\"s\nids internal:text=\"c\\\\d\"i\nids internal:text=\"Nothing\"i",
    ),
    (
        "text: click what fails",
        "<p id=p>Save all</p>",
        "click internal:text=\"save\"i\nclick internal:text=\"Save\"s",
    ),
    (
        "text: click two matches",
        "<p>Save</p><p>Save all</p>",
        "click internal:text=\"Save\"s\nclick internal:text=\"Save\"i",
    ),
    (
        "text: click a hidden text",
        "<p hidden>Save</p>",
        "click internal:text=\"Save\"i",
    ),
    (
        "text: click a late text",
        "<p id=p></p><script>setTimeout(() => p.textContent = 'Save', 200)</script>",
        "click internal:text=\"Save\"s\nhidden internal:text=\"Save\"i",
    ),
    (
        "text: runs, expressions and quotes of text=",
        "<div id=d>Save <b id=b>it</b> now</div><p id=p>say 'x'</p><p id=e>a  b</p><p id=q>it's here</p>",
        "ids text=\"Save\"\nids text='now'\nids text=save it\nids text=/Save\\s+it/\nids text=/a b/\nids text=/a  b/\nids text=\"say 'x'\"\nids text=it's here >> visible=true\nids \"it\"\nids 'it'\nids text=\"it\" >> nth=0",
    ),
    (
        "label: fields by their label",
        "<label for=a>Email</label><input id=a><label>Email address <input id=b></label><input id=c aria-label='Your email'><span id=l>Email</span><input id=d aria-labelledby=l><label for=e>Email</label><input id=e type=hidden>\
         <label for=f>E-mail</label><input id=f><input id=g placeholder=Email><label for=h>Email</label><textarea id=h></textarea><div id=i aria-label=Email></div><label for=j>Email</label><button id=j>x</button><label for=k hidden>Email</label><input id=k>",
        "ids internal:label=\"email\"i\nids internal:label=\"Email\"s\nids internal:label=\"email\"s\nids internal:label=/^Your/\nids internal:label=\"Email address\"s",
    ),
    (
        "label: fill by a label",
        "<label for=a>Email</label><input id=a><label for=b>Email of a friend</label><input id=b>",
        "fill internal:label=\"Email\"s|x\nread-value #a\nfill internal:label=\"friend\"i|y\nread-value #b\nfill internal:label=\"email\"i|z",
    ),
    (
        "label: fill a missing label",
        "<label for=a>Email</label><input id=a>",
        "fill internal:label=\"Emails\"i|x",
    ),
    (
        "label: fill a hidden and a disabled field",
        "<label for=a>One</label><input id=a disabled>",
        "ids internal:label=\"One\"i\nfill internal:label=\"One\"i|x",
    ),
    (
        "attr and testid",
        "<input id=a placeholder='Search all'><input id=b placeholder=search><img id=c alt=Logo src=data:,><p id=d title='a \"b\" >> c'>x</p><p id=e data-testid=row>x</p><p id=f data-testid=row-2>x</p><p id=g data-testid=Row>x</p>",
        "ids internal:attr=[placeholder=\"search\"i]\nids internal:attr=[placeholder=\"search\"s]\nids internal:attr=[alt=\"logo\"i]\nids internal:attr=[title=\"a \\\"b\\\" >> c\"s]\nids internal:testid=[data-testid=\"row\"s]\nids internal:testid=[data-testid=\"row\"i]\nids internal:testid=[data-testid=/^row/]\nids data-testid=row\nids internal:attr=[placeholder=/all$/]",
    ),
    (
        "attr: click two and none",
        "<p id=e data-testid=row>x</p><p id=f title=row>x</p><p id=g title=rows>x</p>",
        "click internal:testid=[data-testid=\"row\"s]\nclick internal:attr=[title=\"row\"s]\nclick internal:attr=[title=\"row\"i]",
    ),
    (
        "has-text, has, and, or, chain",
        "<ul id=u><li id=a>One <button id=ab>Go</button></li><li id=b>Two <button id=bb disabled>Go</button></li><li id=c>One two</li></ul>",
        "ids li >> internal:has-text=\"one\"i\nids li >> internal:has-text=\"One two\"s\nids li >> internal:has-not-text=\"one\"i\nids li >> internal:has=\"button\"\nids li >> internal:has=\"internal:role=button[name=\\\"go\\\"i]\"\nids li >> internal:has-not=\"button\"\n\
         ids li >> internal:has-text=\"two\"i >> internal:has=\"button\" >> button\nids button >> internal:and=\"[disabled]\"\nids #c >> internal:or=\"button\"\nids li >> internal:chain=\"button >> nth=0\"\nclick li >> internal:has-text=\"One\"i >> internal:role=button[name=\"go\"i]\nclick li >> internal:has-text=\"Two\"i >> internal:role=button[name=\"go\"i]",
    ),
    // --- Playwright's pseudo-classes in CSS -------------------------------------------------------
    (
        "css: has",
        "<div id=a class=card><h2>One</h2><button id=ab>Edit</button></div><div id=b class=card><h2>Two</h2><button id=bb>Edit</button></div><div id=c class=card><p><button id=cb>Edit</button></p></div><div id=d class=card></div>",
        "ids .card:has(button)\nids .card:has(> button)\nids .card:has(h2:has-text(\"two\"))\nids .card:has(h2:text-is(\"One\")) button\nids .card:not(:has(button))\nids h2:has(+ button)\nids .card:has(~ #c)\nids .card:has(h2, p)\nids .card:has(:text(\"edit\"):visible) > button\nids .card:has(p button)\nids .card:has(.card button)\nclick .card:has(h2:has-text(\"Two\")) button",
    ),
    (
        "css: click what has not",
        "<div class=card><h2>One</h2><button id=b>Edit</button></div>",
        "click .card:has(h2:has-text(\"Two\")) button",
    ),
    (
        "css: click two that have",
        "<div class=card><h2>One</h2><button>Edit</button></div><div class=card><h2>One more</h2><button>Edit</button></div>",
        "click .card:has(h2:has-text(\"One\")) button",
    ),
    (
        "css: has that holds late, and goes",
        "<div id=a class=card><button id=b>Edit</button></div><script>setTimeout(() => a.insertAdjacentHTML('beforeend', '<h2 id=h>New</h2>'), 150); setTimeout(() => h.remove(), 450)</script>",
        "click .card:has(h2:text(\"new\")) button\nhidden .card:has(h2)\nvisible .card:has(h2)",
    ),
    (
        "css: has of something hidden",
        "<div id=a class=card><p hidden>Off</p><button id=b>Edit</button></div>",
        "ids .card:has(p)\nids .card:has(p:visible)\nids .card:has-text(\"off\")\nclick .card:has(p:visible) button",
    ),
    (
        "css: texts in the middle",
        "<ul id=u><li id=a>Apple <a id=al href=#>Buy</a></li><li id=b>Apple pie <a id=bl href=#>Buy</a></li><li id=c hidden>Apple <a id=cl href=#>Buy</a></li></ul>",
        "ids li:has-text(\"apple\") a\nids li:has-text(\"pie\") > a\nids li:has-text(\"Apple\"):visible > a\nids li:text(\"apple\")\nids li:text-is(\"Apple\")\nids ul:visible li:first-child a:text-is(\"Buy\")\nids li:has-text(\"pie\") ~ li\nids li:not(:has-text(\"pie\")) a\nids li:not(:visible)\nids li:is(:has-text(\"pie\"), :first-child)\nids :text-matches(\"^b.y$\", \"i\")\nids :nth-match(li a, 2)\nids li:has-text('apple'), a:text('buy')",
    ),
    (
        "css: click a text in the middle",
        "<div id=r><b>Row 1</b><a id=a>Edit</a></div><div><b>Row 11</b><a id=b>Edit</a></div>",
        "click div:has(b:text-is(\"Row 1\")) a\nclick div:has-text(\"Row 11\") a\nclick div:has-text(\"Row 1\") a",
    ),
    (
        "css: inside a part",
        "<section id=s><div id=out><p id=p><span id=i>x</span></p></div></section>",
        "ids #out >> div span\nids #out >> section span\nids #out >> p span\nids #out >> :scope\nids #out >> :scope > p\nids #out >> > p\nids #out >> #out\nids :scope\nids #out:has(section span)\nids #out:has(:scope > p)\nids #out:has(:scope > span)\nids section >> p >> span",
    ),
    (
        "css: across shadow roots",
        "<div id=host class=h><i id=light>x</i></div><script>host.attachShadow({mode:'open'}).innerHTML = '<p id=in><b id=deep>In</b></p><i id=dark>x</i>'</script>",
        "ids #host b\nids .h > p > b\nids .h i\nids div:has(b)\nids div:has-text(\"in\")\nids p b, #light\nids #host >> b\nids div:has(> p)",
    ),
    (
        "css: escapes and strings",
        "<p id=a class=md:flex data-x='a]b'>it's \"x\"</p><p id=b class='1st' data-x='a,b'>tab</p>",
        "ids .md\\:flex\nids [data-x=\"a]b\"]\nids [data-x='a,b'], .md\\:flex\nids .\\31 st\nids p:has-text(\"it's \\\"x\\\"\")\nids p:has-text('it\\'s')\nids p:has-text(\"\\74 ab\")\nids P\nids p:HAS-TEXT(\"tab\")\nids [data-x^=\"A\" i]",
    ),
    (
        "parts: order, nth and visible",
        "<div id=a><b id=a1>1</b><b id=a2 hidden>2</b></div><div id=b><b id=b1>1</b><b id=b2>2</b></div>",
        "ids div >> b\nids div >> b >> nth=1\nids div >> nth=1 >> b\nids div >> nth=-1 >> b >> nth=0\nids b >> nth=-2\nids b >> nth=9\nids b >> visible=true\nids b >> visible=false\nids b >> visible=true >> nth=1\nids div >> visible=true >> b >> visible=true >> nth=-1\nids b >> xpath=..\nids div >> //b[2]\nids div >> xpath=./b[1]",
    ),
    (
        "parts: a role inside a part",
        "<form id=f><button id=a type=button>Save</button></form><form id=g><button id=b type=button>Save</button></form>",
        "ids #g >> internal:role=button[name=\"Save\"i]\nclick #g >> internal:role=button[name=\"Save\"i]\nclick form >> nth=0 >> internal:role=button[name=\"Save\"i]\nclick internal:role=button[name=\"Save\"i] >> nth=1\nclick form >> internal:role=button[name=\"Save\"i]",
    ),
    // --- Values that a helper puts between quotes as they come ------------------------------------
    (
        "value: with a quote",
        "<button id=a>Say \"hi\"</button><button id=b>Say</button>",
        "hidden internal:role=button[name=\"Say \"hi\"\"i]",
    ),
    (
        "value: with a quote, in CSS",
        "<p id=a>Say \"hi\"</p>",
        "hidden p:has-text(\"Say \"hi\"\")",
    ),
    (
        "value: with a quote, given",
        "<p id=a>Say \"hi\"</p>",
        "hidden internal:text=\"Say \"hi\"\"i",
    ),
    (
        "value: that closes the quotes and adds a part",
        "<button id=a>x</button><div id=b>y</div>",
        "ids internal:role=button[name=\"x\"i] >> xpath=..\nids p:has-text(\"x\"), div:has-text(\"y\")\nhidden internal:role=button[name=\"x\"i] >> foo=bar\"i]",
    ),
    (
        "value: with backslashes",
        "<button id=a>C:\\new</button><button id=b>C:new</button><button id=c>\\</button>",
        "ids internal:role=button[name=\"C:\\new\"i]\nids internal:role=button[name=\"C:\\\\new\"i]\nids button:has-text(\"C:\\\\new\")\nids button:has-text(\"C:\\new\")\nids text=\"C:\\new\"\nids internal:text=\"C:\\\\new\"s",
    ),
    (
        "value: with a backslash at its end",
        "<button id=a>x\\</button>",
        "hidden internal:role=button[name=\"x\\\"i]",
    ),
    (
        "value: with >>",
        "<button id=a>a >> b</button><button id=b>a</button>",
        "ids internal:role=button[name=\"a >> b\"i]\nids button:has-text(\"a >> b\")\nids text=\"a >> b\"\nids internal:text=\">>\"i",
    ),
    (
        "value: with an apostrophe and brackets",
        "<button id=a>it's [1] (2)</button>",
        "ids internal:role=button[name=\"it's [1] (2)\"i]\nids button:has-text(\"it's [1] (2)\")\nids internal:text=\"it's [1] (2)\"s",
    ),
    (
        "value: empty",
        "<button id=a>x</button><button id=b></button>",
        "ids internal:role=button[name=\"\"i]\nids internal:role=button[name=\"\"s]\nids button:has-text(\"\")\nids button:text-is(\"\")\nids button >> internal:has-text=\"\"s",
    ),
    (
        "value: with a line break",
        "<button id=a>a b</button>",
        "ids internal:role=button[name=\"a@NL@b\"s]",
    ),
    (
        "value: with a line break, in CSS",
        "<button id=a>a b</button>",
        "hidden button:has-text(\"a@NL@b\")",
    ),
    (
        "value: with a line break, given",
        "<button id=a>a b</button>",
        "hidden internal:text=\"a@NL@b\"i",
    ),
    (
        "simple selectors, which need nothing else",
        "<div id=a class='x y' data-x='1 2'><input id=b name=n type=checkbox disabled><p id=c class=x></p></div><div id=host></div><script>host.attachShadow({mode:'open'}).innerHTML = '<p id=d class=x name=n></p>'</script>",
        "ids .x\nids p.x\nids [name=n]\nids [name=\"n\"]\nids input[type=\"checkbox\"][name]\nids .x.y[data-x=\"1 2\"]\nids css=#d\nids nothing\nids #nothing\nids css=.x\nids INPUT",
    ),
    // --- What nobody can read is an error, never nothing ------------------------------------------
    ("unknown: engine", "<p>A</p>", "hidden foo=bar"),
    (
        "unknown: internal engine",
        "<p>A</p>",
        "hidden internal:foo=bar",
    ),
    (
        "unknown: pseudo-class",
        "<p>A</p>",
        "hidden p:contains(\"B\")",
    ),
    (
        "unknown: attribute of a role",
        "<p>A</p>",
        "hidden role=button[foo=\"x\"]",
    ),
    (
        "unknown: state of a role",
        "<p>A</p>",
        "hidden role=heading[checked]",
    ),
    (
        "unknown: name that isn't closed",
        "<p>A</p>",
        "hidden internal:role=button[name=\"x]",
    ),
    (
        "unknown: text without quotes",
        "<p>A</p>",
        "hidden p:has-text(B)",
    ),
    (
        "unknown: has without anything",
        "<p>A</p>",
        "hidden p:has()",
    ),
    ("unknown: end after a combinator", "<p>A</p>", "hidden p >"),
    (
        "unknown: text that isn't closed",
        "<p>A</p>",
        "hidden p:has-text(\"B)",
    ),
    ("unknown: pseudo-element", "<p>A</p>", "hidden p::before"),
    (
        "unknown: filter that isn't quoted",
        "<p>A</p>",
        "hidden p >> internal:has=b",
    ),
    ("unknown: xpath", "<p>A</p>", "hidden xpath=//["),
    ("unknown: role", "<p>A</p>", "hidden role=buton"),
    ("unknown: nth", "<p>A</p>", "hidden p >> nth=one"),
    ("unknown: visible", "<p>A</p>", "hidden p >> visible=yes"),
    (
        "unknown: filter in front",
        "<p>A</p>",
        "hidden visible=true",
    ),
    (
        "unknown: text= of a given text",
        "<p>A</p>",
        "hidden internal:text=B",
    ),
    ("unknown: place", "<p>A</p><b>B</b>", "hidden p:near(i)"),
    ("unknown: capture", "<p>A</p>", "hidden *css=i >> b"),
    ("unknown: end of a comment", "<p>A</p>", "hidden -->b"),
    ("unknown: no letter", "<p>A</p>", "hidden .a\\0"),
    (
        "unknown: a sign that is escaped",
        "<p>A</p>",
        "hidden p, .\\-",
    ),
    (
        "unknown: no letter in a text",
        "<p>A</p>",
        "hidden p[title=\"\\0\"]",
    ),
    (
        "letters by their number",
        KNOWN,
        "ids #\\6c 1\nids #\\00006c1\nids li[class=\"\\61\"]",
    ),
    (
        "css: places among the elements of a list",
        KNOWN,
        "ids li:nth-child(1 of .a, :not(.a))\nids li:nth-child(2 of .a, #l4)\nids li:nth-last-child(odd of :is(.a, #l2))\nids :nth-child(1 of form > input, ul > li.a)\nids li:nth-child(1 of :has(b), #l3):visible\nids li:nth-child(even of li:nth-child(n + 2 of li))\nids ul:has(> :nth-child(1 of #l4))\nids li:nth-child(1 of #l2) + li",
    ),
    (
        "unknown: Playwright's own class among the elements of a list",
        "<ul><li>A</li></ul>",
        "hidden li:nth-child(1 of :visible)",
    ),
    (
        "unknown: Playwright's own text among the elements of a list",
        "<ul><li>A</li></ul>",
        "hidden li:nth-last-child(1 of li:has-text(\"B\"))",
    ),
];

/// Selectors that Playwright takes and this engine refuses, so that a mistake can't pass for an absence.
pub const DIFFERENT: &[(&str, &str, &str)] = &[
    ("unknown: role", "[]", "Selector []"),
    ("unknown: nth", "[]", "Selector []"),
    ("unknown: visible", "[]", "Selector []"),
    ("unknown: filter in front", "[]", "Selector []"),
    ("unknown: text= of a given text", "[]", "Selector []"),
    ("unknown: no letter", "[]", "Selector []"),
    ("unknown: no letter in a text", "[]", "Selector []"),
    // Not covered.
    ("unknown: place", "[]", "Selector []"),
    ("unknown: capture", "[]", "Selector []"),
];

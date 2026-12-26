Interpreted-Text Roles
======================

Interpreted text is the generic inline construct: the parser reads
`plain interpreted text` with no role at all, and an explicit role
when the document names one.

The standard roles carry their own semantics: :emphasis:`stressed
words`, :strong:`bold words`, :literal:`inline code`, :sub:`subscript`
and :sup:`superscript`.

A role may also carry a reference rather than a style. The :ref:`role
target` role points at a section by name, and the :doc:`references`
role points at another document by name.

.. _role target:

Defining a role
---------------

A document extends the role vocabulary with a directive. The class
argument names the role the new one inherits from.

.. role:: accent(emphasis)

The role is then available to the rest of the document, so
:accent:`this text is accented` renders with the inherited emphasis.

Directives
==========

A directive is a block named by its type, and the reStructuredText
directives in use here show the three parts a directive can carry: an
argument on the directive line, options indented under it, and content
indented under both.

.. contents:: Table of Contents
   :depth: 2
   :local:

An admonition takes its argument as the admonition title and its
options as a class, with the admonition body as content.

.. note:: Watch out
   :class: warning

   The directive content is indented under the options.

A figure directive takes the image path as its argument, the image
options it forwards, and a caption as its content.

.. figure:: diagram.png
   :width: 200px
   :alt: Diagram

   A captioned figure.

A code block names its language as the argument and carries the source
as content.

.. code-block:: ruby
   :linenos:

   puts 1

A directive with no argument at all still round-trips with its name.

.. rubric:: A rubric is a heading that is not in the table of contents
